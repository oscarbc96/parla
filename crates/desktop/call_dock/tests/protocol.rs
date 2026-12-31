//! The lines on the pipe, both ways.

use call_dock::{Command, Menu};

fn menu(mute: &str) -> Menu {
    Menu {
        mute: mute.into(),
        show: "Mostra la trucada".into(),
        leave: "Surt".into(),
    }
}

#[test]
fn a_menu_survives_the_pipe() {
    let m = menu("Silencia");
    let line = m.encode();
    assert!(!line.contains('\n'), "one line per message: {line:?}");
    assert_eq!(Menu::decode(&line), Some(m));
}

/// A translation may not break the framing.
#[test]
fn a_label_with_a_separator_stays_one_label() {
    let line = menu("Mute\tor\nnot").encode();
    assert!(!line.contains('\n'));
    assert_eq!(Menu::decode(&line), Some(menu("Mute or not")));
}

#[test]
fn a_line_that_is_not_a_menu_is_ignored() {
    for line in [
        "",
        "menu",
        "menu\ta\tb",
        "menu\ta\tb\tc\td",
        "quit\ta\tb\tc",
    ] {
        assert_eq!(Menu::decode(line), None, "{line:?}");
    }
}

#[test]
fn every_command_survives_the_pipe() {
    for c in [
        Command::Show,
        Command::ToggleMute,
        Command::Leave,
        Command::Hide,
    ] {
        assert_eq!(Command::decode(c.encode()), Some(c));
        assert!(!c.encode().is_empty());
    }
}

#[test]
fn an_unknown_command_does_nothing() {
    for line in ["", "quit", "SHOW", "show now"] {
        assert_eq!(Command::decode(line), None, "{line:?}");
    }
}
