//! User group frames (`subteam_*`): UNVERIFIED, synthetic fixtures shaped after the
//! public event shapes (docs/providers/slack/web-client/people.md).

use slack_realtime::event::{SlackEvent, parse_frame};

fn frame(name: &str) -> SlackEvent {
    let text = std::fs::read_to_string(format!(
        "{}/tests/fixtures/usergroups/{name}.json",
        env!("CARGO_MANIFEST_DIR")
    ))
    .unwrap();
    parse_frame(text.trim()).unwrap()
}

#[test]
fn created_carries_the_group_and_its_members() {
    let SlackEvent::UserGroupUpserted {
        id,
        handle,
        name,
        description,
        deleted,
        user_count,
        users,
        created,
    } = frame("subteam_created")
    else {
        panic!("not a group upsert");
    };
    assert_eq!(
        (id.as_str(), handle.as_str(), name.as_str()),
        ("S0000009", "ops", "Operations")
    );
    assert_eq!(description, "On call and infra");
    assert!(!deleted && created);
    assert_eq!(user_count, 2);
    assert_eq!(users.unwrap(), ["U0000001", "U0000007"]);
}

#[test]
fn updated_with_nulls_keeps_users_unknown() {
    let SlackEvent::UserGroupUpserted {
        description,
        user_count,
        users,
        created,
        ..
    } = frame("subteam_updated_nulls")
    else {
        panic!("not a group upsert");
    };
    assert_eq!(description, "");
    assert_eq!(user_count, 0);
    assert!(users.is_none() && !created);
}

#[test]
fn a_date_delete_marks_the_group_deleted() {
    assert!(matches!(
        frame("subteam_deleted"),
        SlackEvent::UserGroupUpserted { deleted: true, .. }
    ));
}

#[test]
fn members_changed_lists_added_and_removed() {
    assert!(matches!(
        frame("subteam_members_changed"),
        SlackEvent::UserGroupMembersChanged { id, added, removed }
            if id == "S0000001" && added == ["U0000005"] && removed == ["U0000002"]
    ));
    assert!(matches!(
        frame("subteam_members_changed_nulls"),
        SlackEvent::UserGroupMembersChanged { added, removed, .. }
            if added.is_empty() && removed.is_empty()
    ));
}

#[test]
fn self_frames_name_the_group() {
    assert!(matches!(
        frame("subteam_self_added"),
        SlackEvent::UserGroupSelf { id, joined: true } if id == "S0000002"
    ));
    assert!(matches!(
        frame("subteam_self_removed"),
        SlackEvent::UserGroupSelf { id, joined: false } if id == "S0000001"
    ));
}

#[test]
fn a_created_frame_without_a_subteam_is_a_field_error() {
    assert!(parse_frame(r#"{"type":"subteam_created"}"#).is_err());
}
