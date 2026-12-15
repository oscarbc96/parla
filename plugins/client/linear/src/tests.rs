use std::cell::RefCell;
use std::rc::Rc;

use parla_client_plugin_sdk::Error;
use parla_client_plugin_sdk::host::http::{Method, Request, Response};
use parla_client_plugin_sdk::renderer::Rendered;
use parla_client_plugin_sdk::testing::{FakeHost, Invocation, UiCall};
use parla_client_plugin_sdk::types::Context;
use parla_client_plugin_sdk::view::{self, Event, NodeKind, Tone, ViewTree};
use serde_json::{Value, json};

use super::*;
use crate::target::Target;

const MANIFEST: &str = include_str!("../plugin.toml");
const ISSUE: &str = include_str!("../tests/fixtures/issue.json");
const ISSUE_BARE: &str = include_str!("../tests/fixtures/issue-bare.json");
const ISSUE_NULL: &str = include_str!("../tests/fixtures/issue-null.json");
const PROJECT: &str = include_str!("../tests/fixtures/project.json");
const CYCLE: &str = include_str!("../tests/fixtures/cycle.json");
const CYCLE_EMPTY: &str = include_str!("../tests/fixtures/cycle-empty.json");
const ERROR: &str = include_str!("../tests/fixtures/error.json");
const ERROR_AUTH: &str = include_str!("../tests/fixtures/error-auth.json");
const ERROR_RATE: &str = include_str!("../tests/fixtures/error-ratelimit.json");

const VIEW: &str = "link-1";
const ISSUE_URL: &str = "https://linear.app/northwind/issue/ENG-123/sync-stalls-after-the-laptop-wakes";
const PROJECT_URL: &str = "https://linear.app/northwind/project/offline-mode-3f9a1c2b7d4e/overview";
const CYCLE_URL: &str = "https://linear.app/northwind/team/ENG/cycle/12";
const KEY: &str = "lin_api_test_key";

type Calls = Rc<RefCell<Vec<Request>>>;

fn host_signed_out() -> FakeHost {
    let fake = FakeHost::from_manifest(MANIFEST);
    fake.add_view(VIEW);
    for line in include_str!("../i18n/en.ftl").lines() {
        if line.starts_with('#') {
            continue;
        }
        if let Some((key, value)) = line.split_once(" = ") {
            fake.set_string(key, value);
        }
    }
    fake
}

fn host() -> FakeHost {
    let fake = host_signed_out();
    api::save_token(KEY).unwrap();
    fake
}

fn on_api(fake: &FakeHost, respond: impl Fn(&Request) -> Result<Response, Error> + 'static) -> Calls {
    let calls: Calls = Rc::default();
    let seen = calls.clone();
    fake.on_http(move |request| {
        seen.borrow_mut().push(request.clone());
        respond(request)
    });
    calls
}

fn reply(status: u16, body: &str) -> Result<Response, Error> {
    Ok(Response {
        status,
        headers: Vec::new(),
        body: body.as_bytes().to_vec(),
    })
}

fn render_in(fake: &FakeHost, url: &str) -> Rendered {
    fake.set_invocation(Invocation::Background);
    let context = Context {
        workspace: None,
        conversation: None,
        thread: None,
        message: None,
    };
    let rendered = LinearPreviewer::render(VIEW.into(), "linear".into(), url.into(), context)
        .expect("render never fails for a link");
    view::validate(&rendered.tree).expect("a valid tree");
    rendered
}

fn texts(tree: &ViewTree) -> Vec<String> {
    let mut out = Vec::new();
    for node in &tree.nodes {
        match &node.kind {
            NodeKind::Heading(s) | NodeKind::Label(s) | NodeKind::Caption(s) | NodeKind::Chip(s) => {
                out.push(s.clone())
            }
            NodeKind::Text(spans) => out.push(spans.iter().map(|s| s.text.as_str()).collect()),
            NodeKind::Badge(b) => out.push(b.text.clone()),
            NodeKind::Button(b) => out.push(b.label.clone()),
            NodeKind::Callout(c) => {
                out.extend(c.title.clone());
                out.push(c.text.clone());
            }
            NodeKind::Progress(p) => out.extend(p.label.clone()),
            _ => {}
        }
    }
    out
}

#[track_caller]
fn assert_text(tree: &ViewTree, wanted: &str) {
    let all = texts(tree);
    assert!(all.iter().any(|t| t == wanted), "no `{wanted}` in {all:#?}");
}

fn badges(tree: &ViewTree) -> Vec<(String, Tone)> {
    tree.nodes
        .iter()
        .filter_map(|n| match &n.kind {
            NodeKind::Badge(b) => Some((b.text.clone(), b.tone)),
            _ => None,
        })
        .collect()
}

fn buttons(tree: &ViewTree) -> Vec<(String, String)> {
    tree.nodes
        .iter()
        .filter_map(|n| match &n.kind {
            NodeKind::Button(b) => Some((n.id.clone().unwrap(), b.label.clone())),
            _ => None,
        })
        .collect()
}

fn body_of(request: &Request) -> Value {
    serde_json::from_slice(request.body.as_ref().expect("a body")).unwrap()
}

fn header<'a>(request: &'a Request, name: &str) -> Option<&'a str> {
    request
        .headers
        .iter()
        .find(|(key, _)| key.eq_ignore_ascii_case(name))
        .map(|(_, value)| value.as_str())
}

// Manifest.

#[test]
fn manifest_parses_with_the_grants_the_plugin_needs() {
    let manifest: toml::Table = MANIFEST.parse().unwrap();
    assert_eq!(manifest["id"].as_str(), Some("linear"));
    let caps = manifest["capabilities"].as_table().unwrap();
    let network: Vec<_> = caps["network"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|h| h.as_str())
        .collect();
    assert_eq!(network, ["api.linear.app", "linear.app"]);
    assert!(!caps.contains_key("exec"));
    let _ = host_signed_out();
}

// Link parsing.

fn issue(ws: &str, id: &str) -> Option<Target> {
    Some(Target::Issue {
        ws: ws.into(),
        identifier: id.into(),
    })
}

#[test]
fn parses_issue_links() {
    for (url, want) in [
        ("https://linear.app/northwind/issue/ENG-123", issue("northwind", "ENG-123")),
        (ISSUE_URL, issue("northwind", "ENG-123")),
        ("https://linear.app/northwind/issue/eng-9/", issue("northwind", "ENG-9")),
        ("http://linear.app/northwind/issue/ENG-5/x?foo=1#c", issue("northwind", "ENG-5")),
        ("https://linear.app/northwind/issue/ENG-5?comment=abc", issue("northwind", "ENG-5")),
    ] {
        assert_eq!(target::parse(url), want, "{url}");
    }
}

#[test]
fn parses_project_links() {
    let want = Some(Target::Project {
        ws: "northwind".into(),
        slug_id: "3f9a1c2b7d4e".into(),
    });
    assert_eq!(target::parse(PROJECT_URL), want);
    assert_eq!(
        target::parse("https://linear.app/northwind/project/offline-mode-3f9a1c2b7d4e"),
        want
    );
    assert_eq!(
        target::parse("https://linear.app/northwind/project/3f9a1c2b7d4e?x=1"),
        want
    );
}

#[test]
fn parses_cycle_links() {
    let want = Some(Target::Cycle {
        ws: "northwind".into(),
        team_key: "ENG".into(),
        number: 12,
    });
    assert_eq!(target::parse(CYCLE_URL), want);
    assert_eq!(
        target::parse("https://linear.app/northwind/team/eng/cycle/12/"),
        want
    );
}

#[test]
fn rejects_junk() {
    for url in [
        "",
        "https://linear.app/",
        "https://linear.app/northwind",
        "https://linear.app/northwind/issue/",
        "https://linear.app/northwind/issue/ENG",
        "https://linear.app/northwind/issue/ENG-",
        "https://linear.app/northwind/issue/123-ENG",
        "https://linear.app/northwind/issue/ENG-123456789012",
        "https://linear.app/northwind/issue/EN%47-1",
        "https://linear.app/northwind/project/",
        "https://linear.app/northwind/project/offline-mode-xyz!",
        "https://linear.app/northwind/team/ENG/cycle/abc",
        "https://linear.app/northwind/team/ENG/cycle/0x1",
        "https://linear.app/northwind/team/ENG/active",
        "https://linear.app/northwind/views/abc",
        "https://evil.example/northwind/issue/ENG-1",
        "https://linear.app.evil.example/northwind/issue/ENG-1",
        "https://user@linear.app/northwind/issue/ENG-1",
        "ftp://linear.app/northwind/issue/ENG-1",
        "https://linear.app/north wind/issue/ENG-1",
    ] {
        assert_eq!(target::parse(url), None, "{url}");
    }
    let long = format!("https://linear.app/northwind/issue/ENG-1/{}", "a".repeat(3_000));
    assert_eq!(target::parse(&long), None);
}

// Requests.

#[test]
fn issue_request_has_the_query_variables_and_raw_key() {
    let fake = host();
    let calls = on_api(&fake, |_| reply(200, ISSUE));
    render_in(&fake, ISSUE_URL);
    let calls = calls.borrow();
    assert_eq!(calls.len(), 1);
    let request = &calls[0];
    assert_eq!(request.method, Method::Post);
    assert_eq!(request.url, "https://api.linear.app/graphql");
    assert_eq!(header(request, "authorization"), Some(KEY));
    assert_eq!(header(request, "content-type"), Some("application/json"));
    let body = body_of(request);
    assert_eq!(body["variables"], json!({ "identifier": "ENG-123" }));
    let query = body["query"].as_str().unwrap();
    assert!(query.contains("issue(id: $identifier)"), "{query}");
    assert!(query.contains("priorityLabel"));
}

#[test]
fn project_and_cycle_requests() {
    let fake = host();
    let calls = on_api(&fake, |request| {
        if body_of(request)["query"].as_str().unwrap().contains("cycles(") {
            reply(200, CYCLE)
        } else {
            reply(200, PROJECT)
        }
    });
    render_in(&fake, PROJECT_URL);
    render_in(&fake, CYCLE_URL);
    let calls = calls.borrow();
    let project = body_of(&calls[0]);
    assert_eq!(project["variables"], json!({ "slugId": "3f9a1c2b7d4e" }));
    assert!(project["query"].as_str().unwrap().contains("project(id: $slugId)"));
    let cycle = body_of(&calls[1]);
    assert_eq!(cycle["variables"], json!({ "key": "ENG", "number": 12 }));
    assert!(cycle["query"].as_str().unwrap().contains("first: 1"));
}

#[test]
fn auth_header_is_the_raw_key() {
    assert_eq!(api::auth_header("abc"), "abc");
}

// Cards.

#[test]
fn issue_card() {
    let fake = host();
    on_api(&fake, |_| reply(200, ISSUE));
    let rendered = render_in(&fake, ISSUE_URL);
    let tree = &rendered.tree;
    assert_text(tree, "Engineering · ENG-123");
    assert_text(tree, "Sync stalls after the laptop wakes from sleep");
    assert_text(tree, "Assigned to Marta Vidal · Priority: High");
    assert_text(tree, "bug");
    assert_text(tree, "sync");
    assert_eq!(badges(tree), [("In Progress".to_string(), Tone::Info)]);
    assert_eq!(
        buttons(tree),
        [(ids::open(ISSUE_URL_FULL), "Open in Linear".to_string())]
    );
    assert_eq!(rendered.cache_seconds, cards::CACHE_LIVE);
}

const ISSUE_URL_FULL: &str =
    "https://linear.app/northwind/issue/ENG-123/sync-stalls-after-the-laptop-wakes-from-sleep";

#[test]
fn completed_issue_without_assignee_or_labels() {
    let fake = host();
    on_api(&fake, |_| reply(200, ISSUE_BARE));
    let rendered = render_in(&fake, "https://linear.app/northwind/issue/ENG-7");
    let tree = &rendered.tree;
    assert_text(tree, "Unassigned · Priority: No priority");
    assert_eq!(badges(tree), [("Done".to_string(), Tone::Success)]);
    assert_eq!(rendered.cache_seconds, cards::CACHE_SETTLED);
}

#[test]
fn project_card() {
    let fake = host();
    on_api(&fake, |_| reply(200, PROJECT));
    let rendered = render_in(&fake, PROJECT_URL);
    let tree = &rendered.tree;
    assert_text(tree, "Engineering, Design · project");
    assert_text(tree, "Offline mode");
    assert_text(tree, "Lead: Jon Weber · Target 2026-12-20");
    assert_text(tree, "42% complete");
    assert_eq!(badges(tree), [("In progress".to_string(), Tone::Info)]);
}

#[test]
fn cycle_card() {
    let fake = host();
    on_api(&fake, |_| reply(200, CYCLE));
    let rendered = render_in(&fake, CYCLE_URL);
    let tree = &rendered.tree;
    assert_text(tree, "Engineering · cycle 12");
    assert_text(tree, "Polish");
    assert_text(tree, "2026-11-23 to 2026-12-07");
    assert_text(tree, "65% complete");
}

#[test]
fn cycle_without_a_name_is_titled_by_number() {
    let fake = host();
    let mut cycle: Value = serde_json::from_str(CYCLE).unwrap();
    cycle["data"]["cycles"]["nodes"][0]["name"] = Value::Null;
    on_api(&fake, move |_| reply(200, &cycle.to_string()));
    let rendered = render_in(&fake, CYCLE_URL);
    assert_text(&rendered.tree, "Cycle 12");
}

#[test]
fn junk_link_is_cannot_preview_and_calls_nothing() {
    let fake = host();
    let calls = on_api(&fake, |_| reply(200, ISSUE));
    let rendered = render_in(&fake, "https://linear.app/northwind/views/abc");
    assert_text(&rendered.tree, "Cannot preview this link");
    assert!(calls.borrow().is_empty());
}

#[test]
fn unknown_renderer_is_not_found() {
    let fake = host();
    let context = Context {
        workspace: None,
        conversation: None,
        thread: None,
        message: None,
    };
    let result = LinearPreviewer::render(VIEW.into(), "other".into(), ISSUE_URL.into(), context);
    assert!(matches!(result, Err(Error::NotFound)));
    drop(fake);
}

// Failures.

#[test]
fn signed_out_card_asks_for_a_key_without_a_request() {
    let fake = host_signed_out();
    let calls = on_api(&fake, |_| reply(200, ISSUE));
    let rendered = render_in(&fake, ISSUE_URL);
    let tree = &rendered.tree;
    assert!(calls.borrow().is_empty());
    assert_text(tree, "Linear needs an API key");
    assert!(buttons(tree).contains(&(ids::SIGN_IN.to_string(), "Add API key".to_string())));
    assert_eq!(rendered.cache_seconds, cards::CACHE_FAILURE);
}

#[test]
fn http_401_and_403_are_the_signed_out_card() {
    for status in [401, 403] {
        let fake = host();
        on_api(&fake, move |_| reply(status, "{}"));
        let rendered = render_in(&fake, ISSUE_URL);
        assert_text(&rendered.tree, "Linear needs an API key");
    }
}

#[test]
fn graphql_auth_error_is_the_signed_out_card() {
    let fake = host();
    on_api(&fake, |_| reply(200, ERROR_AUTH));
    let rendered = render_in(&fake, ISSUE_URL);
    assert_text(&rendered.tree, "Linear needs an API key");
}

#[test]
fn graphql_error_shows_the_first_message() {
    let fake = host();
    on_api(&fake, |_| reply(200, ERROR));
    let rendered = render_in(&fake, ISSUE_URL);
    let tree = &rendered.tree;
    assert_text(tree, "Could not load this preview");
    assert_text(tree, "Argument Validation Error");
    assert!(!texts(tree).iter().any(|t| t.contains("second message")));
    assert!(buttons(tree).iter().any(|(_, label)| label == "Retry"));
}

#[test]
fn graphql_error_on_a_400_status_still_shows_the_message() {
    let fake = host();
    on_api(&fake, |_| reply(400, ERROR));
    let rendered = render_in(&fake, ISSUE_URL);
    assert_text(&rendered.tree, "Argument Validation Error");
}

#[test]
fn missing_issue_is_not_found() {
    let fake = host();
    on_api(&fake, |_| reply(200, ISSUE_NULL));
    let rendered = render_in(&fake, ISSUE_URL);
    assert_text(
        &rendered.tree,
        "Linear has nothing at this link, or your key cannot see it.",
    );
}

#[test]
fn empty_cycle_list_is_not_found() {
    let fake = host();
    on_api(&fake, |_| reply(200, CYCLE_EMPTY));
    let rendered = render_in(&fake, CYCLE_URL);
    assert_text(
        &rendered.tree,
        "Linear has nothing at this link, or your key cannot see it.",
    );
}

#[test]
fn rate_limits_are_too_many() {
    let fake = host();
    on_api(&fake, |_| reply(429, "{}"));
    let rendered = render_in(&fake, ISSUE_URL);
    assert_text(&rendered.tree, "Too many requests, try again in a minute");
    let fake = host();
    on_api(&fake, |_| reply(200, ERROR_RATE));
    let rendered = render_in(&fake, ISSUE_URL);
    assert_text(&rendered.tree, "Too many requests, try again in a minute");
}

#[test]
fn network_failure_is_offline() {
    let fake = host();
    on_api(&fake, |_| Err(Error::Offline));
    let rendered = render_in(&fake, ISSUE_URL);
    assert_text(
        &rendered.tree,
        "Could not reach Linear. Check your connection and try again.",
    );
}

#[test]
fn server_error_without_a_message_shows_the_status() {
    let fake = host();
    on_api(&fake, |_| reply(502, "<html>bad gateway</html>"));
    let rendered = render_in(&fake, ISSUE_URL);
    assert_text(&rendered.tree, "Could not load this preview");
}

#[test]
fn garbage_body_is_a_failure_not_a_panic() {
    let fake = host();
    on_api(&fake, |_| reply(200, "not json"));
    let rendered = render_in(&fake, ISSUE_URL);
    assert_text(&rendered.tree, "Could not load this preview");
}

// Clicks.

#[test]
fn open_button_opens_the_url_and_retry_reloads() {
    let fake = host();
    on_api(&fake, |_| reply(200, ISSUE));
    render_in(&fake, ISSUE_URL);
    fake.set_invocation(Invocation::UserAction);
    LinearPreviewer::view_event(VIEW.into(), Event::Click(ids::open(ISSUE_URL_FULL))).unwrap();
    assert!(
        fake.ui_calls()
            .iter()
            .any(|c| matches!(c, UiCall::OpenUrl { url } if url == ISSUE_URL_FULL))
    );
    // Only linear.app links open.
    LinearPreviewer::view_event(
        VIEW.into(),
        Event::Click(ids::open("https://evil.example/x")),
    )
    .unwrap();
    assert_eq!(
        fake.ui_calls()
            .iter()
            .filter(|c| matches!(c, UiCall::OpenUrl { .. }))
            .count(),
        1
    );
    LinearPreviewer::view_event(VIEW.into(), Event::Click(ids::retry(ISSUE_URL))).unwrap();
    assert!(
        fake.ui_calls()
            .iter()
            .any(|c| matches!(c, UiCall::Update { view, .. } if view == VIEW))
    );
}
