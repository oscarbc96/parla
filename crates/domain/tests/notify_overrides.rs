//! The Settings table of per-conversation notification overrides: every
//! known conversation whose level, mute or sound differs from the defaults.

use domain::test_support::{cid, conv};
use domain::{ConversationPrefs, NotifyExtras, NotifyLevel, WorkspaceState, notify_overrides};
use settings::WorkspaceKey;

fn state() -> WorkspaceState {
    let mut st = WorkspaceState::new(WorkspaceKey::new("fake", "w1"), 100);
    for (id, name) in [
        ("c1", "general"),
        ("c2", "Announcements"),
        ("c3", "design"),
        ("c4", "random"),
    ] {
        st.conversations.insert(cid(id), conv(id, name));
    }
    st
}

fn ids(st: &WorkspaceState) -> Vec<String> {
    notify_overrides(st)
        .into_iter()
        .map(|o| o.conversation.0.to_string())
        .collect()
}

#[test]
fn no_override_lists_nothing() {
    let mut st = state();
    // A default entry (the server keeps one per conversation) is no override.
    st.caps.notify_prefs = true;
    st.notify_prefs
        .insert(cid("c1"), ConversationPrefs::default());
    assert!(notify_overrides(&st).is_empty());
}

#[test]
fn level_mute_and_sound_overrides_are_listed_by_name() {
    let mut st = state();
    st.local_notify_prefs.insert(
        cid("c1"),
        ConversationPrefs {
            level: NotifyLevel::All,
            muted: false,
        },
    );
    st.local_notify_prefs.insert(
        cid("c2"),
        ConversationPrefs {
            level: NotifyLevel::Default,
            muted: true,
        },
    );
    st.local_notify_extras.insert(
        cid("c3"),
        NotifyExtras {
            sound_off: true,
            ..Default::default()
        },
    );
    // Thread replies alone are not a level or a sound: not listed.
    st.local_notify_extras.insert(
        cid("c4"),
        NotifyExtras {
            threads_off: true,
            ..Default::default()
        },
    );
    assert_eq!(ids(&st), ["c2", "c3", "c1"]);
    let rows = notify_overrides(&st);
    assert!(rows[0].prefs.muted);
    assert!(rows[1].extras.sound_off);
    assert_eq!(rows[2].prefs.level, NotifyLevel::All);
}

#[test]
fn a_conversation_muted_by_the_provider_is_listed() {
    let mut st = state();
    st.conversations.get_mut(&cid("c4")).unwrap().is_muted = true;
    let rows = notify_overrides(&st);
    assert_eq!(rows.len(), 1);
    assert_eq!(*rows[0].conversation, cid("c4"));
    assert!(rows[0].prefs.muted);
}

#[test]
fn the_prefs_in_force_are_the_provider_ones_when_it_keeps_them() {
    let mut st = state();
    st.caps.notify_prefs = true;
    // Parla's own entry is ignored while the provider keeps the levels.
    st.local_notify_prefs.insert(
        cid("c1"),
        ConversationPrefs {
            level: NotifyLevel::Nothing,
            muted: false,
        },
    );
    assert!(notify_overrides(&st).is_empty());
    st.notify_prefs.insert(
        cid("c3"),
        ConversationPrefs {
            level: NotifyLevel::Mentions,
            muted: false,
        },
    );
    assert_eq!(ids(&st), ["c3"]);
}

#[test]
fn an_override_of_an_unknown_conversation_is_not_listed() {
    let mut st = state();
    st.local_notify_prefs.insert(
        cid("gone"),
        ConversationPrefs {
            level: NotifyLevel::All,
            muted: false,
        },
    );
    assert!(notify_overrides(&st).is_empty());
}
