use native_web::{HttpRequest, HttpResponse, REDIRECT_MODE, RequestError};

#[test]
fn a_redirect_is_an_error() {
    assert_eq!(REDIRECT_MODE, "error");
}

#[test]
fn only_https_or_this_machine() {
    assert_eq!(
        HttpRequest::new("get", "https://chat.example.org/v1").check(),
        Ok(())
    );
    assert_eq!(
        HttpRequest::new("GET", "http://127.0.0.1:8085/v1").check(),
        Ok(())
    );
    assert_eq!(
        HttpRequest::new("GET", "http://chat.example.org/v1").check(),
        Err(RequestError::Insecure)
    );
    assert_eq!(
        HttpRequest::new("GET", "javascript:alert(1)").check(),
        Err(RequestError::Insecure)
    );
    assert_eq!(
        HttpRequest::new("TRACE", "https://h/").check(),
        Err(RequestError::Method)
    );
}

#[test]
fn the_token_is_a_header_and_never_printed() {
    let r = HttpRequest::new("get", "https://h/").bearer("s3cret");
    assert_eq!(
        r.headers,
        [("authorization".into(), "Bearer s3cret".into())]
    );
    assert!(!format!("{r:?}").contains("s3cret"));
}

#[test]
fn json_bodies_say_so() {
    let r = HttpRequest::new("post", "https://h/").json(&serde_json::json!({"a": 1}));
    assert_eq!(r.body.as_deref(), Some(br#"{"a":1}"#.as_slice()));
    assert!(
        r.headers
            .iter()
            .any(|(n, v)| n == "content-type" && v == "application/json")
    );
}

#[test]
fn response_headers_match_any_case() {
    let r = HttpResponse {
        status: 204,
        headers: vec![("Retry-After".into(), "3".into())],
        body: vec![],
    };
    assert_eq!(r.header("retry-after"), Some("3"));
    assert!(r.ok());
}

#[test]
fn a_body_declared_over_the_limit_is_not_read() {
    use native_web::request::declared_over;
    assert!(declared_over(Some("11"), Some(10)));
    assert!(declared_over(Some(" 99999999999 "), Some(10)));
    assert!(!declared_over(Some("10"), Some(10)));
    // No limit, no declared length, or a length that is not a number: read it
    // and let the caller's own check on the bytes decide.
    assert!(!declared_over(Some("11"), None));
    assert!(!declared_over(None, Some(10)));
    assert!(!declared_over(Some("many"), Some(10)));
}

#[test]
fn the_body_deadline_grows_with_the_size_limit() {
    use native_web::request::{FETCH_TIMEOUT, body_timeout};
    use std::time::Duration;
    // No limit, or a small one: the plain timeout.
    assert_eq!(body_timeout(None), FETCH_TIMEOUT);
    assert_eq!(body_timeout(Some(0)), FETCH_TIMEOUT);
    assert_eq!(body_timeout(Some(64 * 1024 - 1)), FETCH_TIMEOUT);
    // One more second per 64 KiB of limit.
    assert_eq!(
        body_timeout(Some(64 * 1024)),
        FETCH_TIMEOUT + Duration::from_secs(1)
    );
    assert_eq!(
        body_timeout(Some(64 * 1024 * 1024)),
        FETCH_TIMEOUT + Duration::from_secs(1024)
    );
    // Never overflows.
    assert!(body_timeout(Some(u64::MAX)) >= FETCH_TIMEOUT);
}
