//! The user id inside a call attendee's external user id.

use slack::user_in_call_external_id as user_in;

#[test]
fn bare_user_id_is_taken_as_is() {
    assert_eq!(user_in("U0000002"), Some("U0000002"));
    assert_eq!(user_in("W0000002"), Some("W0000002"));
}

#[test]
fn composite_id_yields_its_user_part() {
    assert_eq!(user_in("T0000001-U0000002-R0000003"), Some("U0000002"));
    assert_eq!(user_in("T0000001-W0000002-R0000003"), Some("W0000002"));
}

#[test]
fn ids_without_a_user_part_map_to_none() {
    assert_eq!(user_in(""), None);
    assert_eq!(user_in("T0000001-R0000003"), None);
    assert_eq!(user_in("someone"), None);
}
