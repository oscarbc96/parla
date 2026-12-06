use parla_web::{Callback, is_callback_path};

#[test]
fn only_the_callback_path_is_the_callback() {
    assert!(is_callback_path("/app/", "/app/callback/"));
    assert!(is_callback_path("/app/", "/app/callback"));
    assert!(!is_callback_path("/app/", "/app/"));
    assert!(!is_callback_path("/app/", "/app/callback/extra"));
    assert!(!is_callback_path("/app/", "/callback/"));
}

#[test]
fn the_callback_follows_the_base_path_the_server_injects() {
    assert!(is_callback_path("/parla/app/", "/parla/app/callback/"));
    assert!(is_callback_path("/parla/app/", "/parla/app/callback"));
    assert!(!is_callback_path("/parla/app/", "/app/callback/"));
}

#[test]
fn a_code_and_a_state() {
    assert_eq!(
        Callback::parse("?code=abc&state=xyz&iss=https%3A%2F%2Fchat.example.com"),
        Some(Callback::Code {
            code: "abc".into(),
            state: "xyz".into(),
            issuer: Some("https://chat.example.com".into()),
        })
    );
}

#[test]
fn an_error_answer() {
    assert_eq!(
        Callback::parse("error=access_denied&error_description=No+thanks&state=s1"),
        Some(Callback::Denied {
            error: "access_denied".into(),
            description: Some("No thanks".into()),
            state: Some("s1".into()),
        })
    );
}

#[test]
fn an_error_wins_over_a_code() {
    assert!(matches!(
        Callback::parse("code=a&state=b&error=server_error"),
        Some(Callback::Denied { .. })
    ));
}

#[test]
fn a_code_without_a_state_is_not_a_callback() {
    assert_eq!(Callback::parse("code=abc"), None);
    assert_eq!(Callback::parse("state=abc"), None);
    assert_eq!(Callback::parse(""), None);
}

#[test]
fn the_answer_is_the_address_the_server_sent_the_browser_to() {
    let answer = Callback::parse("?code=abc&state=xyz&iss=https%3A%2F%2Fchat.example.com").unwrap();
    assert_eq!(
        answer.to_url("https://chat.example.com/"),
        "https://chat.example.com/app/callback/?code=abc&state=xyz&iss=https%3A%2F%2Fchat.example.com"
    );
    let denied =
        Callback::parse("error=access_denied&error_description=No+thanks&state=s1").unwrap();
    assert_eq!(
        denied.to_url("https://h"),
        "https://h/app/callback/?error=access_denied&error_description=No+thanks&state=s1"
    );
}
