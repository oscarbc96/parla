//! Parla's own sidebar sections: create, rename, delete, reorder, and moving a
//! conversation in and out of them.

use components::{
    RemoteCall, SectionOp, SectionPush, apply_section_change, apply_section_op,
    merge_remote_sections, remote_calls, section_of,
};
use domain::{ConversationId, RemoteSection, RemoteSectionId, SectionChange};
use settings::CustomSection;

fn sec(id: u32, name: &str, convs: &[&str]) -> CustomSection {
    CustomSection {
        id,
        name: name.into(),
        conversations: convs.iter().map(|c| c.to_string()).collect(),
        remote: None,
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
fn merge_with_nothing_remote_pushes_everything_unlinked() {
    let local = vec![sec(1, "A", &["c1"]), linked(2, "Dead", &[], "Z")];
    let m = merge_remote_sections(&local, &[]);
    assert_eq!(m.sections, vec![sec(1, "A", &["c1"])]);
    assert_eq!(m.pushes.len(), 1);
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
