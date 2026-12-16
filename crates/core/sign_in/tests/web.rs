use sign_in::{CookieHeader, CookieSnapshot, WebViewSetup, webkit_bridge_script};

fn header(url: &str, header: &str) -> CookieHeader {
    CookieHeader {
        url: url.into(),
        header: header.into(),
    }
}

fn pairs(s: &CookieSnapshot) -> Vec<(String, String, String)> {
    s.cookies()
        .iter()
        .map(|c| (c.domain.clone(), c.name.clone(), c.value.clone()))
        .collect()
}

#[test]
fn values_may_contain_equals_and_whitespace_is_trimmed() {
    let s = CookieSnapshot::from_headers(vec![header(
        "https://a.example.test/",
        "  d=abc==; x = y=z ;  ",
    )]);
    assert_eq!(
        pairs(&s),
        [
            ("a.example.test".into(), "d".into(), "abc==".into()),
            ("a.example.test".into(), "x".into(), "y=z".into()),
        ]
    );
}

#[test]
fn empty_parts_and_empty_names_are_dropped() {
    let s = CookieSnapshot::from_headers(vec![header(
        "https://a.example.test/",
        ";; =nope; novalue; ok=1;",
    )]);
    assert_eq!(
        pairs(&s),
        [("a.example.test".into(), "ok".into(), "1".into())]
    );
}

#[test]
fn duplicates_by_domain_and_name_keep_the_first() {
    let s = CookieSnapshot::from_headers(vec![
        header("https://a.example.test/", "d=1; d=2"),
        header("https://a.example.test/other", "d=3; e=4"),
        header("https://b.example.test/", "d=5"),
    ]);
    assert_eq!(
        pairs(&s),
        [
            ("a.example.test".into(), "d".into(), "1".into()),
            ("a.example.test".into(), "e".into(), "4".into()),
            ("b.example.test".into(), "d".into(), "5".into()),
        ]
    );
}

#[test]
fn non_https_or_unparsable_urls_are_skipped() {
    let s = CookieSnapshot::from_headers(vec![
        header("http://a.example.test/", "d=1"),
        header("not a url", "d=2"),
        header("", "d=3"),
        header("https://c.example.test/", "d=4"),
    ]);
    assert_eq!(
        pairs(&s),
        [("c.example.test".into(), "d".into(), "4".into())]
    );
}

#[test]
fn debug_never_shows_a_header() {
    let h = header("https://a.example.test/", "secret=1");
    assert!(!format!("{h:?}").contains("secret"));
}

#[test]
fn the_bridge_script_forwards_to_the_webkit_handler() {
    let s = webkit_bridge_script("ipc");
    assert!(s.contains("var n=\"ipc\";"));
    assert!(s.contains(
        "window[n]={postMessage:function(b){window.webkit.messageHandlers[n].postMessage(b);}}"
    ));
}

#[test]
fn the_bridge_script_embeds_a_hostile_handler_name_safely() {
    let s = webkit_bridge_script("a\"b\\c</script>\n\u{2028}");
    assert!(
        s.contains(r#"var n="a\"b\\c\u003c/script\u003e\n\u2028";"#),
        "{s}"
    );
    assert!(!s.contains("</script>"));
}

#[test]
fn the_setup_constructor_fills_the_bridge_script() {
    let setup = WebViewSetup::new(None, Vec::new(), "ipc".into(), true, Vec::new());
    assert_eq!(setup.webkit_bridge_script, webkit_bridge_script("ipc"));
}
