//! The command-line and settings tests split from `calls` (they need the `parla-server`
//! binary or its settings, which live in this crate).
use common::env_of;
use parla_server::cli::settings::{build, resolve_all};
use test_support as common;

#[test]
fn media_settings_are_registered_and_build_the_media_config() {
    for k in ["media.url", "media.key", "media.token_ttl_seconds"] {
        assert!(parla_server::cli::settings::key(k).is_some(), "{k}");
    }
    let media = "0123456789abcdef".repeat(2);
    let key = media.as_str();
    let r = resolve_all(
        None,
        &env_of(&[
            ("PARLA_SERVER_MEDIA_URL", "wss://media.example.org"),
            ("PARLA_SERVER_MEDIA_KEY", key),
            ("PARLA_SERVER_MEDIA_TOKEN_TTL_SECONDS", "120"),
        ]),
    )
    .unwrap();
    let (_, c) = build(&r).unwrap();
    let m = c.media.expect("media configured");
    assert_eq!(
        (m.url.as_str(), m.key.as_str(), m.token_ttl_s),
        ("wss://media.example.org", key, 120)
    );
    // Without the url there are no calls; a key alone, a short key and a
    // silly lifetime are errors.
    let (_, c) = build(&resolve_all(None, &env_of(&[])).unwrap()).unwrap();
    assert!(c.media.is_none());
    for env in [
        vec![("PARLA_SERVER_MEDIA_KEY", key)],
        vec![("PARLA_SERVER_MEDIA_URL", "wss://m.example.org")],
        vec![
            ("PARLA_SERVER_MEDIA_URL", "wss://m.example.org"),
            ("PARLA_SERVER_MEDIA_KEY", "short"),
        ],
        vec![
            ("PARLA_SERVER_MEDIA_URL", "wss://m.example.org"),
            ("PARLA_SERVER_MEDIA_KEY", key),
            ("PARLA_SERVER_MEDIA_TOKEN_TTL_SECONDS", "900"),
        ],
    ] {
        let r = resolve_all(None, &env_of(&env)).unwrap();
        assert!(build(&r).is_err(), "{env:?}");
    }
}
