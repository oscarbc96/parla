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
