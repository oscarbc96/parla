use parla_web::{AddressError, normalise_server_address as norm};

#[test]
fn a_bare_host_gets_https() {
    assert_eq!(
        norm("chat.example.com").unwrap(),
        "https://chat.example.com"
    );
    assert_eq!(
        norm("  Chat.Example.com  ").unwrap(),
        "https://chat.example.com"
    );
}

#[test]
fn path_query_fragment_and_slash_are_dropped() {
    assert_eq!(
        norm("https://chat.example.com/some/path/?a=1#frag").unwrap(),
        "https://chat.example.com"
    );
    assert_eq!(
        norm("https://chat.example.com/").unwrap(),
        "https://chat.example.com"
    );
}

#[test]
fn ports_are_kept_and_default_ports_dropped() {
    assert_eq!(
        norm("chat.example.com:8443").unwrap(),
        "https://chat.example.com:8443"
    );
    assert_eq!(
        norm("https://chat.example.com:443").unwrap(),
        "https://chat.example.com"
    );
}

#[test]
fn loopback_defaults_to_http() {
    assert_eq!(norm("localhost:8080").unwrap(), "http://localhost:8080");
    // A typed port is kept even when it is the default of the provisional scheme.
    assert_eq!(norm("localhost:443").unwrap(), "http://localhost:443");
    assert_eq!(
        norm("chat.example.com:443").unwrap(),
        "https://chat.example.com"
    );
    assert_eq!(norm("127.0.0.1:3000").unwrap(), "http://127.0.0.1:3000");
    assert_eq!(norm("[::1]:3000").unwrap(), "http://[::1]:3000");
    assert_eq!(
        norm("http://127.0.0.1:3000/").unwrap(),
        "http://127.0.0.1:3000"
    );
}

#[test]
fn plain_http_is_refused_off_loopback() {
    assert_eq!(norm("http://chat.example.com"), Err(AddressError::Insecure));
}

#[test]
fn other_schemes_and_credentials_are_refused() {
    assert_eq!(norm("ftp://chat.example.com"), Err(AddressError::Scheme));
    assert_eq!(norm("javascript:alert(1)"), Err(AddressError::Scheme));
    assert_eq!(
        norm("https://user:pw@chat.example.com"),
        Err(AddressError::Credentials)
    );
}

#[test]
fn empty_and_malformed_are_refused() {
    assert_eq!(norm(""), Err(AddressError::Empty));
    assert_eq!(norm("   "), Err(AddressError::Empty));
    assert_eq!(norm("https://"), Err(AddressError::Invalid));
    assert_eq!(norm("a b.example.com"), Err(AddressError::Invalid));
}

#[test]
fn a_bare_loopback_host_keeps_no_port_of_its_own() {
    assert_eq!(norm("localhost").unwrap(), "http://localhost");
    assert_eq!(norm("127.0.0.1").unwrap(), "http://127.0.0.1");
    assert_eq!(norm("[::1]").unwrap(), "http://[::1]");
    assert_eq!(norm("http://localhost").unwrap(), "http://localhost");
    assert_eq!(norm("https://localhost").unwrap(), "https://localhost");
}
