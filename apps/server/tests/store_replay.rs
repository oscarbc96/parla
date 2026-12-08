use crate::common;

use common::*;
use parla_protocol::{Event, HistoryQuery, PostMessage};
use parla_server::store::{Perms, Resume, Storage, TrimPolicy};

fn kinds(f: &Fx, user: &str, after: u64) -> Vec<String> {
    f.s.events_after(&f.ws, user, after, 1000)
        .unwrap()
        .events
        .into_iter()
        .map(|e| e.kind)
        .collect()
}

#[test]
fn private_conversation_events_are_invisible_to_non_members() {
    let f = fx();
    let c = f.private("secret", &[&f.bob]);
    f.post(&f.alice, &c.id, "top secret");
    let carol = f.s.events_after(&f.ws, &f.carol, 0, 1000).unwrap();
    assert!(
        carol
            .events
            .iter()
            .all(|e| e.conversation.as_deref() != Some(&c.id)),
        "{:?}",
        carol.events
    );
    let frames = f.s.frames(&f.ws, &f.carol, &carol.events).unwrap();
    assert!(
        !serde_json::to_string(&frames)
            .unwrap()
            .contains("top secret")
    );
    let bob = kinds(&f, &f.bob, 0);
    assert!(bob.contains(&"message_posted".to_string()));
    // Non-members of the workspace get an error.
    let u = f.s.create_user(new_user("dave")).unwrap();
    assert_eq!(
        f.s.events_after(&f.ws, &u.id, 0, 10).unwrap_err().code(),
        parla_protocol::ErrorCode::NotMember
    );
}

#[test]
fn removed_user_gets_own_removal_and_nothing_later() {
    let f = fx();
    let c = f.private("secret", &[&f.bob]);
    let before = f.s.log_head(&f.ws).unwrap();
    f.post(&f.alice, &c.id, "one");
    f.s.remove_member(&f.ws, &f.alice, &c.id, &f.bob).unwrap();
    f.post(&f.alice, &c.id, "after removal");
    let page = f.s.events_after(&f.ws, &f.bob, before, 1000).unwrap();
    let frames = f.s.frames(&f.ws, &f.bob, &page.events).unwrap();
    assert!(frames.iter().any(
        |d| matches!(&d.event, Event::ConversationRemoved { conversation } if *conversation == c.id)
    ));
    assert!(
        frames
            .iter()
            .all(|d| !matches!(d.event, Event::MessagePosted { .. }))
    );
    // A user who left a public channel likewise.
    let p = f.channel("general", &[&f.carol]);
    let h = f.s.log_head(&f.ws).unwrap();
    f.s.leave_conversation(&f.ws, &f.carol, &p.id).unwrap();
    f.post(&f.alice, &p.id, "bye");
    let frames =
        f.s.frames(
            &f.ws,
            &f.carol,
            &f.s.events_after(&f.ws, &f.carol, h, 100).unwrap().events,
        )
        .unwrap();
    assert_eq!(frames.len(), 1);
    assert!(matches!(
        &frames[0].event,
        Event::ConversationRemoved { .. }
    ));
}

#[test]
fn deleted_content_never_appears_in_rebuilt_frames() {
    let f = fx();
    let c = f.channel("general", &[&f.bob]);
    let m =
        f.s.post_message(&f.ws, &f.alice, &c.id, PostMessage::text("leak-me-not"))
            .unwrap();
    // The stored event holds ids only.
    let raw = f.s.events_raw(&f.ws, 0, 1000).unwrap();
    assert!(
        raw.iter()
            .all(|e| !e.payload.to_string().contains("leak-me-not"))
    );
    let live = f.s.frames(&f.ws, &f.bob, &m.events).unwrap();
    assert!(
        serde_json::to_string(&live)
            .unwrap()
            .contains("leak-me-not")
    );
    f.s.edit_message(
        &f.ws,
        &f.alice,
        &c.id,
        m.value.ts,
        parla_protocol::EditMessage {
            text: Some("edited-text".into()),
            ..Default::default()
        },
        &Perms::default(),
    )
    .unwrap();
    // Replay of the old post shows the current state.
    let page = f.s.events_after(&f.ws, &f.bob, 0, 1000).unwrap();
    let json = serde_json::to_string(&f.s.frames(&f.ws, &f.bob, &page.events).unwrap()).unwrap();
    assert!(!json.contains("leak-me-not"));
    assert!(json.contains("edited-text"));
    f.s.delete_message(&f.ws, &f.alice, &c.id, m.value.ts, &Perms::default())
        .unwrap();
    let page = f.s.events_after(&f.ws, &f.bob, 0, 1000).unwrap();
    let frames = f.s.frames(&f.ws, &f.bob, &page.events).unwrap();
    let json = serde_json::to_string(&frames).unwrap();
    assert!(!json.contains("leak-me-not") && !json.contains("edited-text"));
    assert!(
        frames
            .iter()
            .any(|d| matches!(&d.event, Event::MessageDeleted { ts, .. } if *ts == m.value.ts))
    );
    assert!(frames.iter().all(|d| !matches!(
        d.event,
        Event::MessagePosted { .. } | Event::MessageUpdated { .. }
    )));
    // A tombstone with replies likewise carries no content.
    let r = f.post(&f.alice, &c.id, "root-secret");
    f.s.post_message(
        &f.ws,
        &f.bob,
        &c.id,
        PostMessage {
            text: Some("reply".into()),
            thread_root: Some(r.ts),
            ..Default::default()
        },
    )
    .unwrap();
    f.s.delete_message(&f.ws, &f.alice, &c.id, r.ts, &Perms::default())
        .unwrap();
    let page = f.s.events_after(&f.ws, &f.bob, 0, 1000).unwrap();
    let json = serde_json::to_string(&f.s.frames(&f.ws, &f.bob, &page.events).unwrap()).unwrap();
    assert!(!json.contains("root-secret"));
    let h =
        f.s.history(&f.ws, &f.bob, &c.id, &HistoryQuery::default())
            .unwrap();
    assert!(!serde_json::to_string(&h).unwrap().contains("root-secret"));
}

#[test]
fn events_after_paging() {
    let f = fx();
    let c = f.channel("general", &[&f.bob]);
    for i in 0..10 {
        f.post(&f.alice, &c.id, &format!("m{i}"));
    }
    let mut after = 0;
    let mut total = 0;
    loop {
        let p = f.s.events_after(&f.ws, &f.bob, after, 3).unwrap();
        assert!(p.events.len() <= 3);
        total += p.events.len();
        after = p.last_seq;
        if !p.has_more {
            break;
        }
    }
    assert_eq!(after, f.s.log_head(&f.ws).unwrap());
    assert!(total >= 10);
}

#[test]
fn trimming_and_reset_decision() {
    let f = fx();
    let c = f.channel("general", &[]);
    f.clock.set(1_000);
    for i in 0..20 {
        f.clock.advance(10);
        f.post(&f.alice, &c.id, &format!("m{i}"));
    }
    let head = f.s.log_head(&f.ws).unwrap();
    assert_eq!(f.s.oldest_retained(&f.ws).unwrap(), 1);
    assert_eq!(f.s.resume_decision(&f.ws, 0, None).unwrap(), Resume::Ok);
    let epoch = f.s.epoch().unwrap();
    assert_eq!(
        f.s.resume_decision(&f.ws, head, Some(&epoch)).unwrap(),
        Resume::Ok
    );
    // Trim by count.
    let stats =
        f.s.trim_events(
            &f.ws,
            &TrimPolicy {
                max_events: Some(10),
                max_age_us: None,
            },
        )
        .unwrap();
    assert_eq!(stats.removed, head - 10);
    assert_eq!(f.s.oldest_retained(&f.ws).unwrap(), head - 9);
    assert_eq!(f.s.log_head(&f.ws).unwrap(), head);
    // after = oldest - 1 is still resumable; older is not.
    assert_eq!(
        f.s.resume_decision(&f.ws, head - 10, None).unwrap(),
        Resume::Ok
    );
    assert_eq!(
        f.s.resume_decision(&f.ws, head - 11, None).unwrap(),
        Resume::Reset("log_trimmed".into())
    );
    // A cursor from the future (restored server) resets.
    assert_eq!(
        f.s.resume_decision(&f.ws, head + 5, None).unwrap(),
        Resume::Reset("epoch_changed".into())
    );
    // Epoch mismatch.
    assert_eq!(
        f.s.resume_decision(&f.ws, head, Some("e_other")).unwrap(),
        Resume::Reset("epoch_changed".into())
    );
    f.s.rotate_epoch().unwrap();
    assert_eq!(
        f.s.resume_decision(&f.ws, head, Some(&epoch)).unwrap(),
        Resume::Reset("epoch_changed".into())
    );
    // Trim by age: everything older than the cutoff goes, even if the clock went back once.
    let now = f.clock.now_us();
    let stats =
        f.s.trim_events(
            &f.ws,
            &TrimPolicy {
                max_events: None,
                max_age_us: Some(1),
            },
        )
        .unwrap();
    assert!(stats.removed > 0);
    let _ = now;
    // seq never goes backwards, even with an empty log.
    f.s.trim_events(
        &f.ws,
        &TrimPolicy {
            max_events: Some(0),
            max_age_us: None,
        },
    )
    .unwrap();
    assert_eq!(f.s.oldest_retained(&f.ws).unwrap(), head + 1);
    f.post(&f.alice, &c.id, "after trim");
    assert!(f.s.log_head(&f.ws).unwrap() > head);
    assert_eq!(f.s.resume_decision(&f.ws, head, None).unwrap(), Resume::Ok);
    assert_eq!(
        f.s.resume_decision(&f.ws, head - 3, None).unwrap(),
        Resume::Reset("log_trimmed".into())
    );
}

#[test]
fn bootstrap_contents() {
    let f = fx();
    let c = f.channel("general", &[&f.bob]);
    f.private("secret", &[]);
    f.s.create_group(&f.ws, "Platform", 0).unwrap();
    f.post(&f.alice, &c.id, "hello");
    let b = f.s.bootstrap(&f.ws, &f.bob).unwrap();
    assert_eq!(b.self_id, f.bob);
    assert_eq!(b.workspace.id, f.ws);
    assert_eq!(b.conversations.len(), 1, "bob sees only his conversations");
    assert!(b.conversations[0].unread);
    assert_eq!(b.members.len(), 3);
    assert_eq!(b.groups.len(), 1);
    assert_eq!(b.epoch, f.s.epoch().unwrap());
    assert_eq!(b.seq, f.s.log_head(&f.ws).unwrap());
}

#[test]
fn seed_demo_builds_a_workspace() {
    let f = fx();
    let dir = tempfile::tempdir().unwrap();
    let clock = std::sync::Arc::new(parla_server::store::ManualClock::new(1_000));
    let s = parla_server::store::SqliteStorage::open(dir.path().join("d.db"), open_opts(&clock))
        .unwrap();
    let seed = parla_server::store::seed_demo(&s).unwrap();
    assert_eq!(seed.users.len(), 3);
    let b = s.bootstrap(&seed.workspace, &seed.users[0].id).unwrap();
    assert!(b.conversations.len() >= 3);
    let kinds: Vec<_> = b
        .conversations
        .iter()
        .map(|c| c.kind.as_str().to_string())
        .collect();
    for k in ["channel", "private", "direct"] {
        assert!(kinds.iter().any(|x| x == k), "{k} in {kinds:?}");
    }
    let _ = f;
}
