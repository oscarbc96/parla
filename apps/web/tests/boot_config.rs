use parla_web::{BootConfig, BootError, Mode};

#[test]
fn modes_parse_from_the_meta_value() {
    assert_eq!(Mode::parse("embedded"), Some(Mode::Embedded));
    assert_eq!(Mode::parse("site"), Some(Mode::Site));
    assert_eq!(Mode::parse("guest"), Some(Mode::Guest));
    assert_eq!(Mode::parse(" Site "), Some(Mode::Site));
    assert_eq!(Mode::parse("other"), None);
    assert_eq!(Mode::parse(""), None);
}

#[test]
fn embedded_signs_in_to_the_page_origin() {
    let c = BootConfig::from_page(Some("embedded"), "https://chat.example.com").unwrap();
    assert_eq!(c.mode, Mode::Embedded);
    assert_eq!(c.server.as_deref(), Some("https://chat.example.com"));
}

#[test]
fn embedded_on_loopback_http_is_fine() {
    let c = BootConfig::from_page(Some("embedded"), "http://127.0.0.1:8080").unwrap();
    assert_eq!(c.server.as_deref(), Some("http://127.0.0.1:8080"));
}

#[test]
fn the_site_asks_for_a_server() {
    let c = BootConfig::from_page(Some("site"), "https://parla.example.org").unwrap();
    assert_eq!(c.mode, Mode::Site);
    assert_eq!(c.server, None);
}

#[test]
fn guest_never_loads_the_app() {
    let c = BootConfig::from_page(Some("guest"), "https://chat.example.com").unwrap();
    assert!(!c.loads_app());
    assert!(
        BootConfig::from_page(Some("embedded"), "https://chat.example.com")
            .unwrap()
            .loads_app()
    );
}

#[test]
fn a_missing_or_unknown_mode_is_an_error() {
    assert_eq!(
        BootConfig::from_page(None, "https://x.example").unwrap_err(),
        BootError::NoMode
    );
    assert_eq!(
        BootConfig::from_page(Some("bogus"), "https://x.example").unwrap_err(),
        BootError::UnknownMode("bogus".into())
    );
}

#[test]
fn an_embedded_origin_that_is_not_a_server_address_is_an_error() {
    assert!(matches!(
        BootConfig::from_page(Some("embedded"), "null"),
        Err(BootError::Address(_))
    ));
}
