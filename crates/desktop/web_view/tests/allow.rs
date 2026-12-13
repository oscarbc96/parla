use url::Url;
use web_view::{host_allowed, https_host_allowed};

fn u(s: &str) -> Url {
    Url::parse(s).unwrap()
}

#[test]
fn exact_and_subdomain_match() {
    let hosts = ["example.com"];
    assert!(host_allowed(&u("https://example.com/a"), &hosts));
    assert!(host_allowed(&u("https://App.Example.com/a"), &hosts));
}

#[test]
fn look_alike_hosts_do_not_match() {
    let hosts = ["example.com"];
    assert!(!host_allowed(&u("https://badexample.com"), &hosts));
    assert!(!host_allowed(&u("https://example.com.evil.io"), &hosts));
    assert!(!host_allowed(&u("data:text/plain,hi"), &hosts));
}

#[test]
fn https_only() {
    let hosts = ["example.com"];
    assert!(https_host_allowed(&u("https://example.com"), &hosts));
    assert!(!https_host_allowed(&u("http://example.com"), &hosts));
}
