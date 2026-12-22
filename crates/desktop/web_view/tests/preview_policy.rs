//! The sandbox rules of the HTML preview: what may load, where a click goes.

use url::Url;
use web_view::preview::{
    CONTENT_RULES, DOCUMENT_URL, Navigation, Verdict, decide, response_headers,
    rules_cover_lookups, serves,
};

fn go(url: &str, main_frame: bool, clicked: bool) -> Verdict {
    decide(&Navigation {
        url,
        main_frame,
        clicked,
    })
}

#[test]
fn only_the_document_itself_loads() {
    assert_eq!(go(DOCUMENT_URL, true, false), Verdict::Load);
    // A link to a place in the same page.
    assert_eq!(
        go(&format!("{DOCUMENT_URL}#slide-2"), true, true),
        Verdict::Load
    );
    // Never inside a frame, and nothing else under the scheme.
    assert_eq!(go(DOCUMENT_URL, false, false), Verdict::Deny);
    assert_eq!(go(&format!("{DOCUMENT_URL}?x"), true, false), Verdict::Deny);
    assert_eq!(
        go(&format!("{DOCUMENT_URL}other"), true, true),
        Verdict::Deny
    );
    assert_eq!(go("parla-preview://elsewhere/", true, true), Verdict::Deny);
}

#[test]
fn a_page_cannot_navigate_away_on_its_own() {
    for url in [
        "https://example.com/",
        "http://127.0.0.1/",
        "about:blank",
        "file:///etc/passwd",
        "data:text/html,x",
        "javascript:alert(1)",
        "parla://open",
        "blob:null/1",
        "not a url",
        "",
    ] {
        for main_frame in [true, false] {
            assert_eq!(go(url, main_frame, false), Verdict::Deny, "{url}");
        }
    }
}

#[test]
fn a_clicked_web_link_goes_to_the_browser() {
    for url in ["https://example.com/a?b#c", "http://example.com/"] {
        let want = Verdict::OpenInBrowser(Url::parse(url).unwrap());
        assert_eq!(go(url, true, true), want);
        // `target=_blank` has no target frame.
        assert_eq!(go(url, false, true), want);
    }
}

#[test]
fn a_click_reaches_only_the_web() {
    for url in [
        "file:///Applications/Calculator.app",
        "parla://open",
        "mailto:a@example.com",
        "data:text/html,x",
        "javascript:alert(1)",
        "ssh://example.com",
        "x-apple.systempreferences:",
        "about:blank",
        "-a Calculator",
    ] {
        assert_eq!(go(url, true, true), Verdict::Deny, "{url}");
    }
}

/// Before WebKit 621 a `dns-prefetch` link was looked up past the rules.
#[test]
fn an_older_webkit_gets_no_preview() {
    // `CFBundleVersion`: the system's prefix, then WebKit's own version.
    for new in ["20621.1.15.11.10", "21624.5.1.11.3", "21622", "19621.2.5"] {
        assert!(rules_cover_lookups(new), "{new}");
    }
    for old in [
        "20620.2.4.11.6",
        "19618.1.15.11.12",
        "19620",
        "621.1",
        "",
        "x",
        "-20621.1",
    ] {
        assert!(!rules_cover_lookups(old), "{old}");
    }
}

#[test]
fn the_scheme_serves_one_url() {
    assert!(serves("GET", DOCUMENT_URL));
    assert!(!serves("POST", DOCUMENT_URL));
    assert!(!serves("GET", "parla-preview://document/other.js"));
    assert!(!serves("GET", "parla-preview://other/"));
    assert!(!serves("GET", "https://example.com/"));
}

#[test]
fn the_policy_header_starts_from_nothing() {
    let headers = response_headers();
    let get = |name: &str| {
        headers
            .iter()
            .find(|(n, _)| *n == name)
            .map(|(_, v)| *v)
            .unwrap_or_else(|| panic!("no {name}"))
    };
    let csp: Vec<&str> = get("Content-Security-Policy")
        .split(';')
        .map(str::trim)
        .collect();
    for want in [
        "default-src 'none'",
        "script-src 'none'",
        "connect-src 'none'",
        "frame-src 'none'",
        "object-src 'none'",
        "media-src 'none'",
        "form-action 'none'",
        "base-uri 'none'",
        "sandbox allow-popups",
    ] {
        assert!(csp.contains(&want), "missing {want}: {csp:?}");
    }
    // What is allowed comes from the file: inline styles and data: only.
    for directive in &csp {
        for source in directive.split_whitespace().skip(1) {
            assert!(
                ["'none'", "'unsafe-inline'", "data:", "allow-popups"].contains(&source),
                "{directive}"
            );
        }
        if directive.contains("'unsafe-inline'") {
            assert!(directive.starts_with("style-src "), "{directive}");
        }
    }
    assert_eq!(get("Content-Type"), "text/html; charset=utf-8");
    assert_eq!(get("X-DNS-Prefetch-Control"), "off");
    assert_eq!(get("Referrer-Policy"), "no-referrer");
    assert_eq!(get("Cache-Control"), "no-store");
}

#[test]
fn the_content_rules_block_everything_but_the_document_and_data() {
    let rules: Vec<&str> = CONTENT_RULES
        .lines()
        .filter(|l| l.contains("url-filter"))
        .collect();
    assert_eq!(rules.len(), 3);
    assert!(rules[0].contains(r#""url-filter":".*""#) && rules[0].contains(r#""block""#));
    assert!(rules[1].contains(r#""^parla-preview://document/$""#));
    assert!(rules[2].contains(r#""^data:""#));
    for exception in &rules[1..] {
        assert!(exception.contains("ignore-previous-rules"));
    }
}
