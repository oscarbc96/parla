//! Which tile of a sound picker shows as picked for a stored value.

use settings_window::effective_sound as effective;

#[test]
fn a_known_id_is_picked() {
    let s = sounds::notification_sounds();
    assert_eq!(effective("glass", s, "subtle"), "glass");
    assert_eq!(effective("none", s, "subtle"), "none");
}

#[test]
fn an_unknown_id_shows_the_default_tile() {
    let s = sounds::notification_sounds();
    assert_eq!(effective("gone", s, "subtle"), "subtle");
    assert_eq!(effective("", s, "subtle"), "subtle");
}

#[test]
fn a_ringtone_id_is_unknown_among_notification_sounds_and_the_reverse() {
    assert_eq!(
        effective("marimba", sounds::notification_sounds(), "subtle"),
        "subtle"
    );
    assert_eq!(
        effective("pop", sounds::ringtones(), "parla-chime"),
        "parla-chime"
    );
    assert_eq!(
        effective("carillon", sounds::ringtones(), "parla-chime"),
        "carillon"
    );
}
