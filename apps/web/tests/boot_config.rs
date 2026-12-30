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
    let c = BootConfig::from_page(
        Some("embedded"),
        "https://chat.example.com/app/",
        "https://chat.example.com",
    )
    .unwrap();
    assert_eq!(c.mode, Mode::Embedded);
    assert_eq!(c.server.as_deref(), Some("https://chat.example.com"));
}

#[test]
fn embedded_on_loopback_http_is_fine() {
    let c = BootConfig::from_page(
        Some("embedded"),
        "http://127.0.0.1:8080/app/",
        "http://127.0.0.1:8080",
    )
    .unwrap();
    assert_eq!(c.server.as_deref(), Some("http://127.0.0.1:8080"));
}

#[test]
fn the_site_asks_for_a_server() {
    let c = BootConfig::from_page(Some("site"), "/app/", "https://parla.example.org").unwrap();
    assert_eq!(c.mode, Mode::Site);
    assert_eq!(c.server, None);
}

#[test]
fn guest_never_loads_the_app() {
    let c = BootConfig::from_page(Some("guest"), "/app/", "https://chat.example.com").unwrap();
    assert!(!c.loads_app());
    assert!(
        BootConfig::from_page(
            Some("embedded"),
            "https://chat.example.com/app/",
            "https://chat.example.com"
        )
        .unwrap()
        .loads_app()
    );
}

#[test]
fn only_the_demo_keeps_no_choices() {
    let keeps = |mode| {
        BootConfig::from_page(
            Some(mode),
            "https://chat.example.com/app/",
            "https://chat.example.com",
        )
        .unwrap()
        .keeps_choices()
    };
    assert!(keeps("embedded"));
    assert!(keeps("site"));
    assert!(!keeps("demo"));
}

#[test]
fn a_missing_or_unknown_mode_is_an_error() {
    assert_eq!(
        BootConfig::from_page(None, "/app/", "https://x.example").unwrap_err(),
        BootError::NoMode
    );
    assert_eq!(
        BootConfig::from_page(Some("bogus"), "/app/", "https://x.example").unwrap_err(),
        BootError::UnknownMode("bogus".into())
    );
}

#[test]
fn an_embedded_origin_that_is_not_a_server_address_is_an_error() {
    assert!(matches!(
        BootConfig::from_page(Some("embedded"), "/app/", "null"),
        Err(BootError::Address(_))
    ));
}

#[test]
fn a_prefixed_server_keeps_its_prefix_in_the_server_and_the_base() {
    let c = BootConfig::from_page(
        Some("embedded"),
        "https://chat.example.com/parla/app/",
        "https://chat.example.com",
    )
    .unwrap();
    assert_eq!(c.server.as_deref(), Some("https://chat.example.com/parla"));
    assert_eq!(c.base_path(), "/parla/app/");
    assert_eq!(c.asset_url("Inter.ttf"), "/parla/app/assets/Inter.ttf");
    assert_eq!(c.callback_path(), "/parla/app/callback/");
}

#[test]
fn a_relative_base_is_taken_against_the_page_origin() {
    let c = BootConfig::from_page(Some("embedded"), "/app/", "https://chat.example.com").unwrap();
    assert_eq!(c.server.as_deref(), Some("https://chat.example.com"));
    assert_eq!(c.base_path(), "/app/");
}

#[test]
fn the_public_base_sets_the_server_but_assets_stay_paths_behind_a_proxy() {
    // The page was fetched from an internal address; the server says its public one.
    let c = BootConfig::from_page(
        Some("embedded"),
        "https://chat.example.com/app/",
        "http://10.0.0.5:8080",
    )
    .unwrap();
    assert_eq!(c.server.as_deref(), Some("https://chat.example.com"));
    // The API base is the public address; the assets stay on the page's own
    // origin (the CSP only allows `'self'`), so they are paths.
    assert_eq!(c.asset_url("a.js"), "/app/assets/a.js");
    assert_eq!(c.callback_url(), "https://chat.example.com/app/callback/");
}

#[test]
fn the_site_callback_is_on_the_page_origin() {
    let c = BootConfig::from_page(Some("site"), "/app/", "https://parla.example.org").unwrap();
    assert_eq!(c.callback_url(), "https://parla.example.org/app/callback/");
}

#[test]
fn an_embedded_base_must_end_in_app() {
    assert!(matches!(
        BootConfig::from_page(
            Some("embedded"),
            "https://chat.example.com/x/",
            "https://chat.example.com"
        ),
        Err(BootError::Address(_))
    ));
}

#[test]
fn a_plain_http_base_off_loopback_is_insecure() {
    assert_eq!(
        BootConfig::from_page(
            Some("embedded"),
            "http://chat.example.com/app/",
            "http://chat.example.com"
        )
        .unwrap_err(),
        BootError::Address(parla_web::AddressError::Insecure)
    );
}
