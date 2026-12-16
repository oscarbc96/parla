use std::cell::RefCell;
use std::rc::Rc;

use parla_client_plugin_sdk::Error;
use parla_client_plugin_sdk::host::http::{Method, Request, Response};
use parla_client_plugin_sdk::renderer::Rendered;
use parla_client_plugin_sdk::testing::{FakeHost, Invocation, UiCall};
use parla_client_plugin_sdk::types::Context;
use parla_client_plugin_sdk::view::{
    self, Event, FieldValue, NodeKind, SubmitEvent, Tone, ViewTree,
};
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
const ISSUE_FULL: &str = include_str!("../tests/fixtures/issue-full.json");
const VIEWER: &str = include_str!("../tests/fixtures/viewer.json");
const TEAMS: &str = include_str!("../tests/fixtures/teams.json");
const COMMENT_CREATED: &str = include_str!("../tests/fixtures/comment-created.json");
const ISSUE_UPDATED: &str = include_str!("../tests/fixtures/issue-updated.json");
const ISSUE_CREATED: &str = include_str!("../tests/fixtures/issue-created.json");
const ERROR: &str = include_str!("../tests/fixtures/error.json");
const ERROR_AUTH: &str = include_str!("../tests/fixtures/error-auth.json");
const ERROR_RATE: &str = include_str!("../tests/fixtures/error-ratelimit.json");

const VIEW: &str = "link-1";
const ISSUE_URL: &str =
    "https://linear.app/northwind/issue/ENG-123/sync-stalls-after-the-laptop-wakes";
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

fn on_api(
    fake: &FakeHost,
    respond: impl Fn(&Request) -> Result<Response, Error> + 'static,
) -> Calls {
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
            NodeKind::Heading(s)
            | NodeKind::Label(s)
            | NodeKind::Caption(s)
            | NodeKind::Chip(s) => out.push(s.clone()),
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
        (
            "https://linear.app/northwind/issue/ENG-123",
            issue("northwind", "ENG-123"),
        ),
        (ISSUE_URL, issue("northwind", "ENG-123")),
        (
            "https://linear.app/northwind/issue/eng-9/",
            issue("northwind", "ENG-9"),
        ),
        (
            "http://linear.app/northwind/issue/ENG-5/x?foo=1#c",
            issue("northwind", "ENG-5"),
        ),
        (
            "https://linear.app/northwind/issue/ENG-5?comment=abc",
            issue("northwind", "ENG-5"),
        ),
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
    let long = format!(
        "https://linear.app/northwind/issue/ENG-1/{}",
        "a".repeat(3_000)
    );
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
        if body_of(request)["query"]
            .as_str()
            .unwrap()
            .contains("cycles(")
        {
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
    assert!(
        project["query"]
            .as_str()
            .unwrap()
            .contains("project(id: $slugId)")
    );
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
        [
            (ids::open(ISSUE_URL_FULL), "Open in Linear".to_string()),
            (ids::panel(ISSUE_URL_FULL), "Open panel".to_string()),
        ]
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

// Panels and writes.

/// Answers each request by what it asks; `mutation` is the reply to any
/// mutation.
fn on_linear(fake: &FakeHost, mutation: &'static str) -> Calls {
    on_api(fake, move |request| {
        let query = body_of(request)["query"]
            .as_str()
            .unwrap_or_default()
            .to_string();
        let body = if query.starts_with("mutation") {
            mutation
        } else if query.contains("viewer {") {
            VIEWER
        } else if query.contains("teams(first") {
            TEAMS
        } else {
            ISSUE_FULL
        };
        reply(200, body)
    })
}

fn mutations(calls: &Calls) -> Vec<Value> {
    calls
        .borrow()
        .iter()
        .map(body_of)
        .filter(|body| {
            body["query"]
                .as_str()
                .is_some_and(|q| q.starts_with("mutation"))
        })
        .collect()
}

fn opened(fake: &FakeHost, panel: &str) -> (String, ViewTree) {
    fake.ui_calls()
        .into_iter()
        .rev()
        .find_map(|call| match call {
            UiCall::OpenPanel {
                panel: p,
                view,
                tree,
            } if p == panel => Some((view, tree)),
            _ => None,
        })
        .unwrap_or_else(|| panic!("panel {panel} not opened"))
}

fn last_patch(fake: &FakeHost, node: &str) -> ViewTree {
    fake.ui_calls()
        .into_iter()
        .rev()
        .find_map(|call| match call {
            UiCall::Patch { node: n, tree, .. } if n == node => Some(tree),
            _ => None,
        })
        .unwrap_or_else(|| panic!("no patch of {node}"))
}

fn patches(fake: &FakeHost) -> usize {
    fake.ui_calls()
        .iter()
        .filter(|call| matches!(call, UiCall::Patch { .. }))
        .count()
}

fn last_update(fake: &FakeHost) -> ViewTree {
    fake.ui_calls()
        .into_iter()
        .rev()
        .find_map(|call| match call {
            UiCall::Update { tree, .. } => Some(tree),
            _ => None,
        })
        .expect("an update")
}

fn field(tree: &ViewTree, id: &str) -> Option<String> {
    tree.nodes.iter().find_map(|node| match &node.kind {
        NodeKind::Input(i) | NodeKind::Textarea(i) if node.id.as_deref() == Some(id) => {
            Some(i.value.clone())
        }
        _ => None,
    })
}

fn press<'a>(view: &str, form: &str, mut values: Vec<(&'a str, FieldValue)>, button: &'a str) {
    values.push((button, FieldValue::Toggle(true)));
    LinearPreviewer::view_event(
        view.into(),
        Event::Submit(SubmitEvent {
            form: form.into(),
            values: values
                .into_iter()
                .map(|(k, v)| (k.to_string(), v))
                .collect(),
        }),
    )
    .unwrap();
}

fn text(value: &str) -> FieldValue {
    FieldValue::Text(value.into())
}

fn choice(value: &str) -> FieldValue {
    FieldValue::Choice(value.into())
}

fn click(view: &str, node: &str) {
    LinearPreviewer::view_event(view.into(), Event::Click(node.into())).unwrap();
}

/// The issue panel, open with the issue loaded.
fn issue_panel(fake: &FakeHost, mutation: &'static str) -> (String, Calls) {
    fake.set_invocation(Invocation::UserAction);
    let calls = on_linear(fake, mutation);
    click(VIEW, &ids::panel(ISSUE_URL_FULL));
    let (view, _) = opened(fake, "issue");
    (view, calls)
}

#[test]
fn manifest_has_the_panels_and_the_message_action() {
    let manifest: toml::Table = MANIFEST.parse().unwrap();
    let ids_of = |key: &str| -> Vec<String> {
        manifest[key]
            .as_array()
            .unwrap()
            .iter()
            .map(|t| t["id"].as_str().unwrap().to_string())
            .collect()
    };
    assert_eq!(ids_of("panels"), ["login", "issue", "new-issue"]);
    assert_eq!(ids_of("message_actions"), ["create-issue"]);
    let activation: Vec<_> = manifest["activation"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|a| a.as_str())
        .collect();
    for wanted in [
        "render:linear",
        "panel:login",
        "panel:issue",
        "message_action:create-issue",
    ] {
        assert!(activation.contains(&wanted), "{wanted} missing");
    }
    let read = manifest["capabilities"]["workspace_read"]
        .as_array()
        .unwrap();
    assert!(read.iter().any(|r| r.as_str() == Some("messages:read")));
}

#[test]
fn sign_in_panel_validates_and_stores_the_key_and_sign_out_deletes_it() {
    let fake = host_signed_out();
    fake.set_invocation(Invocation::UserAction);
    let calls = on_linear(&fake, COMMENT_CREATED);
    click(VIEW, ids::SIGN_IN);
    let (view, tree) = opened(&fake, "login");
    assert!(field(&tree, ids::LOGIN_KEY).is_some());
    // An empty key asks for one and sends nothing.
    press(
        &view,
        ids::LOGIN_FORM,
        vec![(ids::LOGIN_KEY, text("  "))],
        ids::LOGIN_SAVE,
    );
    assert!(calls.borrow().is_empty());
    assert_eq!(api::token(), Err(api::Failure::NotSignedIn));
    press(
        &view,
        ids::LOGIN_FORM,
        vec![(ids::LOGIN_KEY, text(KEY))],
        ids::LOGIN_SAVE,
    );
    let sent = calls.borrow();
    assert_eq!(sent.len(), 1);
    assert!(
        body_of(&sent[0])["query"]
            .as_str()
            .unwrap()
            .contains("viewer")
    );
    assert_eq!(header(&sent[0], "authorization"), Some(KEY));
    drop(sent);
    assert_eq!(api::token(), Ok(KEY.to_string()));
    let shown = last_update(&fake);
    assert_text(&shown, &strings::signed_in_as("Marta Vidal"));
    assert!(!texts(&shown).iter().any(|t| t.contains(KEY)));
    click(&view, ids::LOGIN_SIGN_OUT);
    assert_eq!(api::token(), Err(api::Failure::NotSignedIn));
}

#[test]
fn a_rejected_key_is_not_stored() {
    let fake = host_signed_out();
    fake.set_invocation(Invocation::UserAction);
    on_api(&fake, |_| reply(401, ERROR_AUTH));
    click(VIEW, ids::SIGN_IN);
    let (view, _) = opened(&fake, "login");
    press(
        &view,
        ids::LOGIN_FORM,
        vec![(ids::LOGIN_KEY, text(KEY))],
        ids::LOGIN_SAVE,
    );
    assert_eq!(api::token(), Err(api::Failure::NotSignedIn));
    assert_text(&last_update(&fake), &strings::t("login-rejected"));
}

#[test]
fn issue_panel_shows_the_issue_and_its_comments() {
    let fake = host();
    let (_view, calls) = issue_panel(&fake, COMMENT_CREATED);
    assert!(mutations(&calls).is_empty());
    let tree = last_update(&fake);
    view::validate(&tree).unwrap();
    for wanted in [
        "Sync stalls after the laptop wakes from sleep",
        "Reproduced on macOS 15.",
        "Looking at the wake handler.",
    ] {
        assert!(
            texts(&tree).iter().any(|t| t.contains(wanted)),
            "no `{wanted}` in {:#?}",
            texts(&tree)
        );
    }
    let labels: Vec<_> = buttons(&tree).into_iter().map(|(_, l)| l).collect();
    assert!(labels.contains(&"Change status".to_string()), "{labels:?}");
    assert!(labels.contains(&"Comment".to_string()), "{labels:?}");
}

#[test]
fn comment_needs_a_second_press_and_keeps_text_on_keep_editing() {
    let fake = host();
    let (view, calls) = issue_panel(&fake, COMMENT_CREATED);
    let form = ids::Write::Comment.form();
    let ask = ids::Write::Comment.ask();
    press(
        &view,
        &form,
        vec![(ids::COMMENT_BODY, text("Fixed in 2.4"))],
        &ask,
    );
    assert!(
        mutations(&calls).is_empty(),
        "the first press sends nothing"
    );
    let slot = last_patch(&fake, &ids::Write::Comment.slot());
    let labels: Vec<_> = buttons(&slot).into_iter().map(|(_, l)| l).collect();
    assert!(labels.contains(&"Post".to_string()), "{labels:?}");
    assert!(labels.contains(&"Keep editing".to_string()), "{labels:?}");
    // Keep editing goes back to the form with the text.
    let confirm = ids::Write::Comment.confirm_form();
    press(
        &view,
        &confirm,
        vec![(ids::COMMENT_BODY, text("Fixed in 2.4"))],
        &ids::Write::Comment.back(),
    );
    assert!(mutations(&calls).is_empty());
    let slot = last_patch(&fake, &ids::Write::Comment.slot());
    assert_eq!(
        field(&slot, ids::COMMENT_BODY).as_deref(),
        Some("Fixed in 2.4")
    );
    // Ask again, then confirm.
    press(
        &view,
        &form,
        vec![(ids::COMMENT_BODY, text("Fixed in 2.4"))],
        &ask,
    );
    press(
        &view,
        &confirm,
        vec![(ids::COMMENT_BODY, text("Fixed in 2.4"))],
        &ids::Write::Comment.go(),
    );
    let sent = mutations(&calls);
    assert_eq!(sent.len(), 1);
    assert!(sent[0]["query"].as_str().unwrap().contains("commentCreate"));
    assert_eq!(
        sent[0]["variables"],
        json!({ "input": { "issueId": "iss-1", "body": "Fixed in 2.4" } })
    );
    assert!(
        fake.toasts()
            .iter()
            .any(|(t, _)| *t == strings::t("done-comment"))
    );
}

#[test]
fn an_empty_comment_asks_for_text_and_sends_nothing() {
    let fake = host();
    let (view, calls) = issue_panel(&fake, COMMENT_CREATED);
    press(
        &view,
        &ids::Write::Comment.form(),
        vec![(ids::COMMENT_BODY, text("   "))],
        &ids::Write::Comment.ask(),
    );
    assert!(mutations(&calls).is_empty());
    assert_text(
        &last_patch(&fake, &ids::Write::Comment.slot()),
        &strings::t("comment-first"),
    );
}

#[test]
fn a_refused_comment_shows_linears_message_and_keeps_the_input() {
    let fake = host();
    let (view, calls) = issue_panel(&fake, ERROR);
    let confirm = ids::Write::Comment.confirm_form();
    press(
        &view,
        &ids::Write::Comment.form(),
        vec![(ids::COMMENT_BODY, text("Hello"))],
        &ids::Write::Comment.ask(),
    );
    press(
        &view,
        &confirm,
        vec![(ids::COMMENT_BODY, text("Hello"))],
        &ids::Write::Comment.go(),
    );
    assert_eq!(mutations(&calls).len(), 1);
    let slot = last_patch(&fake, &ids::Write::Comment.slot());
    assert_text(&slot, "Argument Validation Error");
    assert_eq!(field(&slot, ids::COMMENT_BODY).as_deref(), Some("Hello"));
    assert!(
        !fake
            .toasts()
            .iter()
            .any(|(t, _)| *t == strings::t("done-comment"))
    );
}

#[test]
fn status_change_sends_the_state_id_only_after_the_second_press() {
    let fake = host();
    let (view, calls) = issue_panel(&fake, ISSUE_UPDATED);
    let write = ids::Write::State;
    let pick = vec![(ids::STATE_PICK, choice("st-done"))];
    press(&view, &write.form(), pick.clone(), &write.ask());
    assert!(mutations(&calls).is_empty());
    press(&view, &write.confirm_form(), pick, &write.go());
    let sent = mutations(&calls);
    assert_eq!(sent.len(), 1);
    assert!(sent[0]["query"].as_str().unwrap().contains("issueUpdate"));
    assert_eq!(
        sent[0]["variables"],
        json!({ "id": "iss-1", "input": { "stateId": "st-done" } })
    );
    assert!(
        fake.toasts()
            .iter()
            .any(|(t, _)| *t == strings::t("done-state"))
    );
}

#[test]
fn a_state_the_team_does_not_have_is_ignored() {
    let fake = host();
    let (view, calls) = issue_panel(&fake, ISSUE_UPDATED);
    let write = ids::Write::State;
    let before = patches(&fake);
    press(
        &view,
        &write.form(),
        vec![(ids::STATE_PICK, choice("st-other"))],
        &write.ask(),
    );
    assert!(mutations(&calls).is_empty());
    assert_eq!(patches(&fake), before);
}

#[test]
fn assignee_change_and_unassign_send_the_user_id_or_null() {
    let fake = host();
    let (view, calls) = issue_panel(&fake, ISSUE_UPDATED);
    let write = ids::Write::Assignee;
    for (pick, expected) in [("u-2", json!("u-2")), (ids::UNASSIGNED, Value::Null)] {
        let values = vec![(ids::ASSIGNEE_PICK, choice(pick))];
        press(&view, &write.form(), values.clone(), &write.ask());
        press(&view, &write.confirm_form(), values, &write.go());
        let sent = mutations(&calls);
        let last = sent.last().unwrap();
        assert_eq!(
            last["variables"],
            json!({ "id": "iss-1", "input": { "assigneeId": expected } })
        );
    }
    assert_eq!(mutations(&calls).len(), 2);
}

#[test]
fn create_issue_from_a_message_prefills_and_creates_after_confirmation() {
    let fake = host();
    fake.set_invocation(Invocation::UserAction);
    let calls = on_linear(&fake, ISSUE_CREATED);
    let values = vec![
        (ids::MESSAGE_ACTION_ID, text("create-issue")),
        (
            ids::MESSAGE_TEXT,
            text("Login fails on Safari\nSteps: open the page"),
        ),
        (ids::MESSAGE_LINK, text("https://chat.example/m/1")),
    ];
    LinearPreviewer::view_event(
        VIEW.into(),
        Event::Submit(SubmitEvent {
            form: ids::MESSAGE_ACTION_FORM.into(),
            values: values
                .into_iter()
                .map(|(k, v)| (k.to_string(), v))
                .collect(),
        }),
    )
    .unwrap();
    let (view, tree) = opened(&fake, "new-issue");
    assert_eq!(
        field(&tree, ids::NEW_TITLE).as_deref(),
        Some("Login fails on Safari")
    );
    let description = field(&tree, ids::NEW_DESCRIPTION).unwrap();
    assert!(description.contains("Steps: open the page"));
    assert!(description.ends_with("https://chat.example/m/1"));
    assert!(mutations(&calls).is_empty());
    let write = ids::Write::NewIssue;
    let fields = vec![
        (ids::NEW_TEAM, choice("team-1")),
        (ids::NEW_TITLE, text("Login fails on Safari")),
        (ids::NEW_DESCRIPTION, text(&description)),
    ];
    press(&view, &write.form(), fields.clone(), &write.ask());
    assert!(
        mutations(&calls).is_empty(),
        "the first press sends nothing"
    );
    press(&view, &write.confirm_form(), fields, &write.go());
    let sent = mutations(&calls);
    assert_eq!(sent.len(), 1);
    assert!(sent[0]["query"].as_str().unwrap().contains("issueCreate"));
    assert_eq!(
        sent[0]["variables"],
        json!({ "input": {
            "teamId": "team-1",
            "title": "Login fails on Safari",
            "description": description,
        } })
    );
    assert_text(&last_update(&fake), &strings::created_text("ENG-200"));
}

#[test]
fn a_message_action_without_a_key_opens_the_sign_in_panel() {
    let fake = host_signed_out();
    fake.set_invocation(Invocation::UserAction);
    on_api(&fake, |_| reply(401, ERROR_AUTH));
    LinearPreviewer::view_event(
        VIEW.into(),
        Event::Submit(SubmitEvent {
            form: ids::MESSAGE_ACTION_FORM.into(),
            values: vec![(ids::MESSAGE_ACTION_ID.into(), text("create-issue"))],
        }),
    )
    .unwrap();
    opened(&fake, "login");
}

#[test]
fn the_message_action_is_exported_for_create_issue_only() {
    let fake = host_signed_out();
    fake.set_invocation(Invocation::UserAction);
    let message = || parla_client_plugin_sdk::types::MessageRef {
        conversation: "c1".into(),
        message: "m1".into(),
    };
    let context = || Context {
        workspace: None,
        conversation: None,
        thread: None,
        message: None,
    };
    assert!(
        <LinearPreviewer as parla_client_plugin_sdk::Plugin>::message_action(
            "create-issue".into(),
            message(),
            context()
        )
        .is_ok()
    );
    assert!(matches!(
        <LinearPreviewer as parla_client_plugin_sdk::Plugin>::message_action(
            "other".into(),
            message(),
            context()
        ),
        Err(Error::NotFound)
    ));
}

/// Asks for `asked`, then confirms with `confirmed`: nothing is written unless
/// they are the same value.
fn ask_then_confirm_other(write: ids::Write, field_id: &'static str, asked: &str, other: &str) {
    let fake = host();
    let (view, calls) = if write == ids::Write::NewIssue {
        fake.set_invocation(Invocation::UserAction);
        let calls = on_linear(&fake, ISSUE_CREATED);
        LinearPreviewer::view_event(
            VIEW.into(),
            Event::Submit(SubmitEvent {
                form: ids::MESSAGE_ACTION_FORM.into(),
                values: vec![(ids::MESSAGE_ACTION_ID.into(), text("create-issue"))],
            }),
        )
        .unwrap();
        (opened(&fake, "new-issue").0, calls)
    } else {
        issue_panel(&fake, ISSUE_UPDATED)
    };
    let with = |pick: &str| {
        let mut values = vec![(field_id, choice(pick))];
        if write == ids::Write::NewIssue {
            values.push((ids::NEW_TITLE, text("A title")));
        }
        values
    };
    press(&view, &write.form(), with(asked), &write.ask());
    press(&view, &write.confirm_form(), with(other), &write.go());
    assert!(
        mutations(&calls).is_empty(),
        "a value that was not confirmed was written"
    );
    // The confirmation is drawn again for the new value, then it writes.
    let slot = last_patch(&fake, &write.slot());
    let labels: Vec<_> = buttons(&slot).into_iter().map(|(_, l)| l).collect();
    assert!(labels.contains(&"Keep editing".to_string()), "{labels:?}");
    press(&view, &write.confirm_form(), with(other), &write.go());
    assert_eq!(mutations(&calls).len(), 1);
}

#[test]
fn a_changed_state_is_asked_again_before_it_is_written() {
    ask_then_confirm_other(ids::Write::State, ids::STATE_PICK, "st-todo", "st-done");
}

#[test]
fn a_changed_assignee_is_asked_again_before_it_is_written() {
    ask_then_confirm_other(ids::Write::Assignee, ids::ASSIGNEE_PICK, "u-1", "u-2");
}

#[test]
fn a_changed_team_is_asked_again_before_a_new_issue_is_created() {
    ask_then_confirm_other(ids::Write::NewIssue, ids::NEW_TEAM, "team-1", "team-2");
}

#[test]
fn a_comment_over_the_cap_and_an_unknown_assignee_say_so() {
    let fake = host();
    let (view, calls) = issue_panel(&fake, COMMENT_CREATED);
    let long = "x".repeat(panel::MAX_BODY_BYTES + 1);
    press(
        &view,
        &ids::Write::Comment.form(),
        vec![(ids::COMMENT_BODY, text(&long))],
        &ids::Write::Comment.ask(),
    );
    assert_text(
        &last_patch(&fake, &ids::Write::Comment.slot()),
        &strings::t("comment-too-long"),
    );
    press(
        &view,
        &ids::Write::Assignee.form(),
        vec![(ids::ASSIGNEE_PICK, choice("u-99"))],
        &ids::Write::Assignee.ask(),
    );
    assert_text(
        &last_patch(&fake, &ids::Write::Assignee.slot()),
        &strings::t("assignee-unknown"),
    );
    assert!(mutations(&calls).is_empty());
}

#[test]
fn the_issue_query_asks_for_the_newest_comments() {
    assert!(graphql::ISSUE_FULL.contains("comments(first: 20, orderBy: createdAt)"));
}
