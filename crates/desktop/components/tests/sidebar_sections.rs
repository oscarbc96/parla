//! Parla's own sidebar sections: create, rename, delete, reorder, and moving a
//! conversation in and out of them.

use components::{
    ChangeContext, DirtyPush, RemoteCall, SectionJob, SectionOp, SectionPush, apply_section_change,
    apply_section_change_with, apply_section_op, deleted_remote, mark_dirty, merge_remote_sections,
    merge_remote_sections_with, remote_calls, resolve_job, section_jobs, section_of,
};
use domain::{ConversationId, RemoteSection, RemoteSectionId, SectionChange};
use settings::CustomSection;

fn sec(id: u32, name: &str, convs: &[&str]) -> CustomSection {
    CustomSection {
        id,
        name: name.into(),
        conversations: convs.iter().map(|c| c.to_string()).collect(),
        remote: None,
        dirty: false,
    }
}

fn names(s: &[CustomSection]) -> Vec<(u32, &str)> {
    s.iter().map(|s| (s.id, s.name.as_str())).collect()
}

#[test]
fn create_appends_with_a_fresh_id_and_trims_the_name() {
    let mut s = vec![sec(3, "Focus", &[])];
    assert!(apply_section_op(
        &mut s,
        SectionOp::Create {
            name: "  Clients ".into()
        }
    ));
    assert_eq!(names(&s), [(3, "Focus"), (4, "Clients")]);
    assert!(!apply_section_op(
        &mut s,
        SectionOp::Create { name: "   ".into() }
    ));
    assert_eq!(s.len(), 2);
    let mut empty = Vec::new();
    apply_section_op(&mut empty, SectionOp::Create { name: "A".into() });
    assert_eq!(names(&empty), [(1, "A")]);
}

#[test]
fn long_names_are_cut() {
    let mut s = Vec::new();
    apply_section_op(
        &mut s,
        SectionOp::Create {
            name: "x".repeat(200),
        },
    );
    assert_eq!(s[0].name.chars().count(), components::SECTION_NAME_MAX);
}

#[test]
fn rename_and_delete() {
    let mut s = vec![sec(1, "Focus", &["C1"]), sec(2, "Clients", &[])];
    assert!(apply_section_op(
        &mut s,
        SectionOp::Rename {
            id: 2,
            name: "Partners".into()
        }
    ));
    assert!(!apply_section_op(
        &mut s,
        SectionOp::Rename {
            id: 2,
            name: "Partners".into()
        }
    ));
    assert!(!apply_section_op(
        &mut s,
        SectionOp::Rename {
            id: 9,
            name: "X".into()
        }
    ));
    assert!(apply_section_op(&mut s, SectionOp::Delete { id: 1 }));
    assert!(!apply_section_op(&mut s, SectionOp::Delete { id: 1 }));
    assert_eq!(names(&s), [(2, "Partners")]);
    assert_eq!(section_of(&s, "C1"), None);
}

#[test]
fn reorder_moves_a_section() {
    let mut s = vec![sec(1, "A", &[]), sec(2, "B", &[]), sec(3, "C", &[])];
    assert!(apply_section_op(
        &mut s,
        SectionOp::Reorder { id: 3, to: 0 }
    ));
    assert_eq!(names(&s), [(3, "C"), (1, "A"), (2, "B")]);
    assert!(apply_section_op(
        &mut s,
        SectionOp::Reorder { id: 3, to: 99 }
    ));
    assert_eq!(names(&s), [(1, "A"), (2, "B"), (3, "C")]);
    assert!(!apply_section_op(
        &mut s,
        SectionOp::Reorder { id: 1, to: 0 }
    ));
}

#[test]
fn a_conversation_sits_in_one_section_at_most() {
    let mut s = vec![sec(1, "A", &["C1"]), sec(2, "B", &[])];
    assert!(apply_section_op(
        &mut s,
        SectionOp::MoveConversation {
            conversation: "C1".into(),
            to: Some(2)
        }
    ));
    assert_eq!(section_of(&s, "C1"), Some(2));
    assert!(s[0].conversations.is_empty());
    // Already there, or an unknown section: nothing to write.
    assert!(!apply_section_op(
        &mut s,
        SectionOp::MoveConversation {
            conversation: "C1".into(),
            to: Some(2)
        }
    ));
    assert!(!apply_section_op(
        &mut s,
        SectionOp::MoveConversation {
            conversation: "C1".into(),
            to: Some(7)
        }
    ));
    assert!(apply_section_op(
        &mut s,
        SectionOp::MoveConversation {
            conversation: "C1".into(),
            to: None
        }
    ));
    assert_eq!(section_of(&s, "C1"), None);
}

// ---- sync with the provider's sections ---------------------------------

fn linked(id: u32, name: &str, convs: &[&str], remote: &str) -> CustomSection {
    CustomSection {
        remote: Some(remote.into()),
        dirty: false,
        ..sec(id, name, convs)
    }
}

fn rs(id: &str, name: &str, convs: &[&str]) -> RemoteSection {
    RemoteSection {
        id: RemoteSectionId(id.into()),
        name: name.into(),
        conversations: convs
            .iter()
            .map(|c| ConversationId(std::sync::Arc::from(*c)))
            .collect(),
    }
}

fn rid(s: &str) -> RemoteSectionId {
    RemoteSectionId(s.into())
}

fn cvs(ids: &[&str]) -> Vec<ConversationId> {
    ids.iter()
        .map(|c| ConversationId(std::sync::Arc::from(*c)))
        .collect()
}

#[test]
fn merge_linked_sections_take_the_remote_name_order_and_conversations() {
    let local = vec![
        linked(1, "Old A", &["c1"], "A"),
        linked(2, "Beta", &["c2"], "B"),
    ];
    let remote = vec![rs("B", "Beta 2", &["c3"]), rs("A", "Alpha", &[])];
    let m = merge_remote_sections(&local, &remote);
    assert_eq!(
        m.sections,
        vec![
            linked(2, "Beta 2", &["c3"], "B"),
            linked(1, "Alpha", &[], "A"),
        ]
    );
    assert!(m.pushes.is_empty());
}

#[test]
fn merge_drops_a_linked_section_the_remote_lost() {
    let local = vec![linked(1, "Gone", &["c1"], "X"), linked(2, "Kept", &[], "K")];
    let m = merge_remote_sections(&local, &[rs("K", "Kept", &[])]);
    assert_eq!(m.sections, vec![linked(2, "Kept", &[], "K")]);
    assert!(m.pushes.is_empty());
}

#[test]
fn merge_adopts_an_unlinked_section_of_the_same_name_else_adds_one() {
    let local = vec![sec(4, "Focus", &["c1"]), sec(7, "Mine", &[])];
    let remote = vec![rs("F", "  focus ", &["c2"]), rs("N", "New", &["c9"])];
    let m = merge_remote_sections(&local, &remote);
    // Adopted keeps its local id; the new one gets a fresh id above all.
    assert_eq!(m.sections[0], linked(4, "  focus ", &["c2"], "F"));
    assert_eq!(m.sections[1], linked(8, "New", &["c9"], "N"));
    // "Mine" stays, last, unlinked, and is pushed.
    assert_eq!(m.sections[2], sec(7, "Mine", &[]));
    assert_eq!(
        m.pushes,
        vec![SectionPush {
            local: 7,
            name: "Mine".into(),
            conversations: vec![]
        }]
    );
}

#[test]
fn merge_pushes_what_is_only_local_but_remote_conversations_win() {
    let local = vec![sec(1, "Mine", &["c1", "c2"])];
    let m = merge_remote_sections(&local, &[rs("R", "Theirs", &["c1"])]);
    assert_eq!(
        m.sections,
        vec![linked(2, "Theirs", &["c1"], "R"), sec(1, "Mine", &["c2"])]
    );
    assert_eq!(
        m.pushes,
        vec![SectionPush {
            local: 1,
            name: "Mine".into(),
            conversations: vec!["c2".into()]
        }]
    );
}

#[test]
fn merge_with_nothing_remote_pushes_the_unlinked_and_keeps_the_linked() {
    // An empty answer while sections are linked is a transient failure: the
    // linked ones are not pruned (a live delete event still removes them).
    let local = vec![sec(1, "A", &["c1"]), linked(2, "Kept", &["c2"], "Z")];
    let m = merge_remote_sections(&local, &[]);
    assert_eq!(m.sections, local);
    assert_eq!(m.pushes.len(), 1);
    assert_eq!(m.pushes[0].local, 1);
    // With nothing linked, an empty answer just pushes everything.
    let m = merge_remote_sections(&[sec(1, "A", &[])], &[]);
    assert_eq!(m.sections, vec![sec(1, "A", &[])]);
    assert_eq!(m.pushes.len(), 1);
}

fn dirty(mut s: CustomSection) -> CustomSection {
    s.dirty = true;
    s
}

#[test]
fn merge_keeps_a_dirty_linked_section_and_returns_what_to_send() {
    // Edited offline: renamed, C1 moved in, C2 moved out, now first.
    let local = vec![
        dirty(linked(1, "Mine", &["c1"], "A")),
        linked(2, "B", &[], "B"),
    ];
    let remote = vec![
        rs("B", "B", &[]),
        rs("A", "Theirs", &["c2"]),
        rs("C", "C", &["c1"]),
    ];
    let m = merge_remote_sections(&local, &remote);
    assert_eq!(
        m.sections,
        vec![
            dirty(linked(1, "Mine", &["c1"], "A")),
            linked(2, "B", &[], "B"),
            linked(3, "C", &[], "C"),
        ],
        "the dirty section keeps its name, place and conversations; C1 left C"
    );
    assert_eq!(
        m.dirty_pushes,
        vec![DirtyPush {
            local: 1,
            calls: vec![
                RemoteCall::Rename {
                    id: "A".into(),
                    name: "Mine".into()
                },
                RemoteCall::Move {
                    id: "A".into(),
                    before: Some("B".into())
                },
                RemoteCall::MoveConversation {
                    conversation: "c1".into(),
                    from: Some("C".into()),
                    to: Some("A".into())
                },
                RemoteCall::MoveConversation {
                    conversation: "c2".into(),
                    from: Some("A".into()),
                    to: None
                },
            ]
        }]
    );
    // A clean linked section still takes the provider's state.
    let m = merge_remote_sections(&[linked(1, "Old", &[], "A")], &[rs("A", "New", &[])]);
    assert_eq!(m.sections, vec![linked(1, "New", &[], "A")]);
    assert!(m.dirty_pushes.is_empty());
}

#[test]
fn merge_does_not_bring_back_a_section_deleted_here() {
    let deleted = vec!["X".to_string()];
    let m = merge_remote_sections_with(
        &[linked(1, "Keep", &[], "K")],
        &[rs("K", "Keep", &[]), rs("X", "Gone", &["c1"])],
        &deleted,
    );
    assert_eq!(m.sections, vec![linked(1, "Keep", &[], "K")]);
    assert_eq!(m.deletes, deleted);
    assert_eq!(m.deleted, deleted);
    // The provider no longer has it: the tombstone goes.
    let m = merge_remote_sections_with(
        &[linked(1, "Keep", &[], "K")],
        &[rs("K", "Keep", &[])],
        &deleted,
    );
    assert!(m.deletes.is_empty() && m.deleted.is_empty());
}

#[test]
fn merge_never_leaves_two_sections_with_one_provider_id() {
    let local = vec![linked(1, "A", &[], "R"), linked(2, "A again", &[], "R")];
    let m = merge_remote_sections(&local, &[rs("R", "A", &[])]);
    let ids: Vec<_> = m.sections.iter().filter_map(|s| s.remote.clone()).collect();
    assert_eq!(ids, ["R"]);
}

#[test]
fn change_echo_that_moves_nothing_returns_false() {
    // The section already sits right above `before`: an echo, no write.
    let mut s = vec![linked(1, "A", &[], "A"), linked(2, "B", &[], "B")];
    assert!(!apply_section_change(
        &mut s,
        &SectionChange::Upserted {
            id: rid("A"),
            name: "A".into(),
            before: Some(rid("B"))
        }
    ));
    assert_eq!(names(&s), [(1, "A"), (2, "B")]);
    // Also with an unlinked section between them, which does not count.
    let mut s = vec![
        linked(1, "A", &[], "A"),
        sec(9, "Local", &[]),
        linked(2, "B", &[], "B"),
    ];
    assert!(!apply_section_change(
        &mut s,
        &SectionChange::Upserted {
            id: rid("A"),
            name: "A".into(),
            before: Some(rid("B"))
        }
    ));
    assert_eq!(names(&s), [(1, "A"), (9, "Local"), (2, "B")]);
    // And last, when it already is the last linked one.
    let mut s = vec![linked(1, "A", &[], "A"), sec(9, "Local", &[])];
    assert!(!apply_section_change(
        &mut s,
        &SectionChange::Upserted {
            id: rid("A"),
            name: "A".into(),
            before: None
        }
    ));
}

#[test]
fn change_orders_against_linked_sections_and_unlinked_keep_their_place() {
    let mut s = vec![
        linked(1, "A", &[], "A"),
        sec(9, "Local", &[]),
        linked(2, "B", &[], "B"),
        linked(3, "C", &[], "C"),
    ];
    // A last among the linked: the unlinked one keeps slot 1.
    assert!(apply_section_change(
        &mut s,
        &SectionChange::Upserted {
            id: rid("A"),
            name: "A".into(),
            before: None
        }
    ));
    assert_eq!(names(&s), [(2, "B"), (9, "Local"), (3, "C"), (1, "A")]);
    // A new section lands above its linked neighbour, or after the last
    // linked one, never among the unlinked tail.
    let mut s = vec![linked(1, "A", &[], "A"), sec(9, "Local", &[])];
    assert!(apply_section_change(
        &mut s,
        &SectionChange::Upserted {
            id: rid("N"),
            name: "N".into(),
            before: None
        }
    ));
    assert_eq!(names(&s), [(1, "A"), (10, "N"), (9, "Local")]);
}

#[test]
fn change_ignores_a_deleted_section_and_a_create_in_flight() {
    let deleted = vec!["X".to_string()];
    let mut s = vec![linked(1, "A", &[], "A")];
    let up = SectionChange::Upserted {
        id: rid("X"),
        name: "X".into(),
        before: None,
    };
    let ctx = ChangeContext {
        deleted: &deleted,
        create_pending: false,
    };
    assert!(!apply_section_change_with(&mut s, &up, ctx));
    assert_eq!(s.len(), 1);
    // A create is in flight: an unknown id is its echo, neither added nor
    // adopted by a local section of the same name.
    let mut s = vec![linked(1, "A", &[], "A"), sec(2, "New", &[])];
    let echo = SectionChange::Upserted {
        id: rid("N"),
        name: "New".into(),
        before: None,
    };
    let ctx = ChangeContext {
        deleted: &[],
        create_pending: true,
    };
    assert!(!apply_section_change_with(&mut s, &echo, ctx));
    assert_eq!(s.len(), 2);
    assert_eq!(s[1].remote, None);
    // A known section still applies.
    let rename = SectionChange::Upserted {
        id: rid("A"),
        name: "A2".into(),
        before: None,
    };
    assert!(apply_section_change_with(&mut s, &rename, ctx));
}

#[test]
fn jobs_name_local_sections_and_resolve_when_they_run() {
    let before = vec![sec(1, "Focus", &[])];
    let op = SectionOp::Rename {
        id: 1,
        name: "Deep".into(),
    };
    let mut after = before.clone();
    assert!(apply_section_op(&mut after, op.clone()));
    let jobs = section_jobs(&before, &after, &op);
    assert_eq!(jobs, vec![SectionJob::Rename { local: 1 }]);
    // Not linked yet (its create is in flight): nothing to send.
    assert_eq!(resolve_job(&after, &jobs[0]), None);
    // Once the create linked it, the same job sends the current name.
    after[0].remote = Some("S1".into());
    assert_eq!(
        resolve_job(&after, &jobs[0]),
        Some(RemoteCall::Rename {
            id: "S1".into(),
            name: "Deep".into()
        })
    );
    // Gone meanwhile: nothing.
    assert_eq!(resolve_job(&[], &jobs[0]), None);
    assert!(jobs[0].touches(1) && !jobs[0].touches(2));
}

#[test]
fn edits_of_linked_sections_are_dirty_and_a_delete_keeps_the_id() {
    let before = vec![linked(1, "A", &["c1"], "A"), sec(2, "Local", &[])];
    let mut after = before.clone();
    let op = SectionOp::MoveConversation {
        conversation: "c1".into(),
        to: Some(2),
    };
    assert!(apply_section_op(&mut after, op.clone()));
    mark_dirty(&before, &mut after, &op);
    // The linked section the conversation left is dirty; the local one is not.
    assert!(after[0].dirty && !after[1].dirty);
    let del = SectionOp::Delete { id: 1 };
    assert_eq!(deleted_remote(&before, &del).as_deref(), Some("A"));
    assert_eq!(deleted_remote(&before, &SectionOp::Delete { id: 2 }), None);
}
#[test]
fn change_upsert_adds_renames_and_moves_by_the_link() {
    let mut s = vec![linked(1, "A", &[], "A"), linked(2, "B", &[], "B")];
    // Unknown: added above B, with a fresh local id.
    assert!(apply_section_change(
        &mut s,
        &SectionChange::Upserted {
            id: rid("C"),
            name: "C".into(),
            before: Some(rid("B"))
        }
    ));
    assert_eq!(names(&s), [(1, "A"), (3, "C"), (2, "B")]);
    // Rename.
    assert!(apply_section_change(
        &mut s,
        &SectionChange::Upserted {
            id: rid("A"),
            name: "A2".into(),
            before: Some(rid("C"))
        }
    ));
    assert_eq!(names(&s), [(1, "A2"), (3, "C"), (2, "B")]);
    // Move A last.
    assert!(apply_section_change(
        &mut s,
        &SectionChange::Upserted {
            id: rid("A"),
            name: "A2".into(),
            before: None
        }
    ));
    assert_eq!(names(&s), [(3, "C"), (2, "B"), (1, "A2")]);
    // The same again changes nothing (an echo).
    assert!(!apply_section_change(
        &mut s,
        &SectionChange::Upserted {
            id: rid("A"),
            name: "A2".into(),
            before: None
        }
    ));
}

#[test]
fn change_upsert_links_the_unlinked_section_of_the_same_name() {
    let mut s = vec![sec(1, "Focus", &["c1"])];
    assert!(apply_section_change(
        &mut s,
        &SectionChange::Upserted {
            id: rid("F"),
            name: "focus".into(),
            before: None
        }
    ));
    assert_eq!(s.len(), 1);
    assert_eq!(s[0].remote.as_deref(), Some("F"));
    assert_eq!(s[0].conversations, vec!["c1".to_string()]);
}

#[test]
fn change_delete_and_conversation_changes() {
    let mut s = vec![
        linked(1, "A", &["c1"], "A"),
        linked(2, "B", &[], "B"),
        sec(3, "Local", &["c9"]),
    ];
    // A conversation added to B leaves A.
    assert!(apply_section_change(
        &mut s,
        &SectionChange::ConversationsAdded {
            id: rid("B"),
            conversations: cvs(&["c1", "c2"])
        }
    ));
    assert_eq!(s[0].conversations, Vec::<String>::new());
    assert_eq!(s[1].conversations, vec!["c1".to_string(), "c2".to_string()]);
    assert!(!apply_section_change(
        &mut s,
        &SectionChange::ConversationsAdded {
            id: rid("B"),
            conversations: cvs(&["c1"])
        }
    ));
    assert!(apply_section_change(
        &mut s,
        &SectionChange::ConversationsRemoved {
            id: rid("B"),
            conversations: cvs(&["c1"])
        }
    ));
    assert_eq!(s[1].conversations, vec!["c2".to_string()]);
    // Unknown sections change nothing; the local-only one is never deleted.
    assert!(!apply_section_change(
        &mut s,
        &SectionChange::Deleted { id: rid("nope") }
    ));
    assert!(apply_section_change(
        &mut s,
        &SectionChange::Deleted { id: rid("A") }
    ));
    assert_eq!(names(&s), [(2, "B"), (3, "Local")]);
}

fn calls(before: &[CustomSection], op: SectionOp) -> Vec<RemoteCall> {
    let mut after = before.to_vec();
    assert!(apply_section_op(&mut after, op.clone()));
    remote_calls(before, &after, &op)
}

#[test]
fn edits_become_the_matching_provider_calls() {
    let base = vec![
        linked(1, "A", &["c1"], "A"),
        linked(2, "B", &[], "B"),
        sec(3, "Local", &[]),
    ];
    assert_eq!(
        calls(
            &base,
            SectionOp::Create {
                name: " New ".into()
            }
        ),
        vec![RemoteCall::Create {
            local: 4,
            name: "New".into(),
            before: None
        }]
    );
    assert_eq!(
        calls(
            &base,
            SectionOp::Rename {
                id: 1,
                name: "A2".into()
            }
        ),
        vec![RemoteCall::Rename {
            id: "A".into(),
            name: "A2".into()
        }]
    );
    assert_eq!(
        calls(&base, SectionOp::Delete { id: 2 }),
        vec![RemoteCall::Delete { id: "B".into() }]
    );
    // A first goes last: nothing linked comes after it (Local is unlinked).
    assert_eq!(
        calls(&base, SectionOp::Reorder { id: 1, to: 2 }),
        vec![RemoteCall::Move {
            id: "A".into(),
            before: None
        }]
    );
    // B first: above A.
    assert_eq!(
        calls(&base, SectionOp::Reorder { id: 2, to: 0 }),
        vec![RemoteCall::Move {
            id: "B".into(),
            before: Some("A".into())
        }]
    );
    assert_eq!(
        calls(
            &base,
            SectionOp::MoveConversation {
                conversation: "c1".into(),
                to: Some(2)
            }
        ),
        vec![RemoteCall::MoveConversation {
            conversation: "c1".into(),
            from: Some("A".into()),
            to: Some("B".into())
        }]
    );
    // Out of every section: from only.
    assert_eq!(
        calls(
            &base,
            SectionOp::MoveConversation {
                conversation: "c1".into(),
                to: None
            }
        ),
        vec![RemoteCall::MoveConversation {
            conversation: "c1".into(),
            from: Some("A".into()),
            to: None
        }]
    );
}

#[test]
fn local_only_sections_make_no_provider_call() {
    let base = vec![sec(3, "Local", &[]), sec(4, "Other", &[])];
    assert!(calls(&base, SectionOp::Delete { id: 3 }).is_empty());
    assert!(
        calls(
            &base,
            SectionOp::Rename {
                id: 3,
                name: "X".into()
            }
        )
        .is_empty()
    );
    assert!(
        calls(
            &base,
            SectionOp::MoveConversation {
                conversation: "c1".into(),
                to: Some(3)
            }
        )
        .is_empty()
    );
}
