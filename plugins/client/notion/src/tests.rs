use std::cell::RefCell;
use std::rc::Rc;

use parla_client_plugin_sdk::Error;
use parla_client_plugin_sdk::host::http::{Method, Request, Response};
use parla_client_plugin_sdk::host::secrets;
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
const PAGE: &str = include_str!("../tests/fixtures/page.json");
const ROW: &str = include_str!("../tests/fixtures/row.json");
const BLOCKS: &str = include_str!("../tests/fixtures/blocks.json");
const USER: &str = include_str!("../tests/fixtures/user.json");
const BOT: &str = include_str!("../tests/fixtures/bot.json");
const DATABASE: &str = include_str!("../tests/fixtures/database.json");
const DATABASE_BARE: &str = include_str!("../tests/fixtures/database-bare.json");
const SEARCH: &str = include_str!("../tests/fixtures/search.json");
const COMMENT_CREATED: &str = include_str!("../tests/fixtures/comment-created.json");
const PAGE_CREATED: &str = include_str!("../tests/fixtures/page-created.json");
const ERROR_400: &str = include_str!("../tests/fixtures/error-400.json");
const ERROR_401: &str = include_str!("../tests/fixtures/error-401.json");
const ERROR_404: &str = include_str!("../tests/fixtures/error-404.json");
const ERROR_429: &str = include_str!("../tests/fixtures/error-429.json");

const VIEW: &str = "link-1";
const KEY: &str = "ntn_test_token";
const PAGE_ID: &str = "5f1c3a2b-7d4e-4a9b-8c1d-2e3f4a5b6c7d";
const ROW_ID: &str = "a1b2c3d4-e5f6-4a7b-8c9d-0e1f2a3b4c5d";
const USER_ID: &str = "c0ffee00-1111-4222-8333-444455556666";
const DB_ID: &str = "d4a7e8f9-1234-4abc-9def-0123456789ab";
const DB_BARE_ID: &str = "e5b8f9a0-2345-4bcd-8e01-123456789abc";
const PAGE_URL: &str = "https://www.notion.so/Roadmap-5f1c3a2b7d4e4a9b8c1d2e3f4a5b6c7d";
const ROW_URL: &str = "https://www.notion.so/ws/Fix-sync-a1b2c3d4e5f64a7b8c9d0e1f2a3b4c5d";
/// 2026-12-14T13:00:00Z, three hours after the page was edited.
const NOW: i64 = 1_797_253_200_000;

type Calls = Rc<RefCell<Vec<Request>>>;

fn host_signed_out() -> FakeHost {
    let fake = FakeHost::from_manifest(MANIFEST);
    fake.add_view(VIEW);
    fake.set_now(NOW);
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
    secrets::secret_set(api::TOKEN_SECRET, KEY).unwrap();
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

fn path_of(request: &Request) -> String {
    request
        .url
        .strip_prefix("https://api.notion.com/v1")
        .unwrap_or(&request.url)
        .to_string()
}

fn is_post(request: &Request) -> bool {
    matches!(request.method, Method::Post)
}

/// A workspace where everything answers like the fixtures.
fn routes(request: &Request) -> Result<Response, Error> {
    let path = path_of(request);
    let post = is_post(request);
    match (post, path.as_str()) {
        (false, p) if p == format!("/pages/{PAGE_ID}") => reply(200, PAGE),
        (false, p) if p == format!("/pages/{ROW_ID}") => reply(200, ROW),
        (false, p) if p.starts_with(&format!("/blocks/{PAGE_ID}/children")) => reply(200, BLOCKS),
        (false, p) if p.starts_with("/blocks/") => reply(200, r#"{"results":[],"has_more":false}"#),
        (false, p) if p == format!("/users/{USER_ID}") => reply(200, USER),
        (false, "/users/me") => reply(200, BOT),
        (false, p) if p == format!("/databases/{DB_ID}") => reply(200, DATABASE),
        (false, p) if p == format!("/databases/{DB_BARE_ID}") => reply(200, DATABASE_BARE),
        (true, "/search") => reply(200, SEARCH),
        (true, "/comments") => reply(200, COMMENT_CREATED),
        (true, "/pages") => reply(200, PAGE_CREATED),
        _ => reply(404, ERROR_404),
    }
}

fn with_routes(fake: &FakeHost) -> Calls {
    on_api(fake, routes)
}

fn render_in(fake: &FakeHost, url: &str) -> Rendered {
    fake.set_invocation(Invocation::Background);
    let context = Context {
        workspace: None,
        conversation: None,
        thread: None,
        message: None,
    };
    let rendered = NotionPreviewer::render(VIEW.into(), "notion".into(), url.into(), context)
        .expect("render never fails for a link");
    view::validate(&rendered.tree).expect("a valid tree");
    rendered
}

fn context() -> Context {
    Context {
        workspace: None,
        conversation: None,
        thread: None,
        message: None,
    }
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
            NodeKind::Button(b) => out.push(b.label.clone()),
            NodeKind::Callout(c) => {
                out.extend(c.title.clone());
                out.push(c.text.clone());
            }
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

#[track_caller]
fn assert_no_text(tree: &ViewTree, unwanted: &str) {
    let all = texts(tree);
    assert!(
        !all.iter().any(|t| t == unwanted),
        "`{unwanted}` in {all:#?}"
    );
}

fn chips(tree: &ViewTree) -> Vec<String> {
    tree.nodes
        .iter()
        .filter_map(|n| match &n.kind {
            NodeKind::Chip(s) => Some(s.clone()),
            _ => None,
        })
        .collect()
}

fn callouts(tree: &ViewTree) -> Vec<(Tone, String)> {
    tree.nodes
        .iter()
        .filter_map(|n| match &n.kind {
            NodeKind::Callout(c) => Some((c.tone, c.text.clone())),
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

fn posts(calls: &Calls) -> Vec<Request> {
    calls
        .borrow()
        .iter()
        .filter(|r| is_post(r) && path_of(r) != "/search")
        .cloned()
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
    NotionPreviewer::view_event(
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
    NotionPreviewer::view_event(view.into(), Event::Click(node.into())).unwrap();
}

/// The page panel, open with the page loaded.
fn page_panel(fake: &FakeHost) -> (String, Calls) {
    fake.set_invocation(Invocation::UserAction);
    let calls = with_routes(fake);
    click(VIEW, &ids::panel(PAGE_URL));
    let (view, _) = opened(fake, "page");
    (view, calls)
}

fn message_action(fake: &FakeHost, text_value: &str, link: &str) -> String {
    fake.set_invocation(Invocation::UserAction);
    NotionPreviewer::view_event(
        VIEW.into(),
        Event::Submit(SubmitEvent {
            form: ids::MESSAGE_ACTION_FORM.into(),
            values: vec![
                (
                    ids::MESSAGE_ACTION_ID.into(),
                    text(ids::SAVE_MESSAGE_ACTION),
                ),
                (ids::MESSAGE_TEXT.into(), text(text_value)),
                (ids::MESSAGE_LINK.into(), text(link)),
            ],
        }),
    )
    .unwrap();
    opened(fake, "new-row").0
}

fn new_fields<'a>(db: &'a str, title: &'a str, body: &'a str) -> Vec<(&'a str, FieldValue)> {
    vec![
        (ids::NEW_DATABASE, choice(db)),
        (ids::NEW_TITLE, text(title)),
        (ids::NEW_BODY, text(body)),
    ]
}

// Manifest.

#[test]
fn manifest_has_the_grants_and_contributions() {
    let manifest: toml::Table = MANIFEST.parse().unwrap();
    assert_eq!(manifest["id"].as_str(), Some("notion"));
    // Nothing runs plugin `[[commands]]`: /notion is the way to save a draft.
    assert!(!manifest.contains_key("namespace"));
    assert!(!manifest.contains_key("commands"));
    let caps = manifest["capabilities"].as_table().unwrap();
    let network: Vec<_> = caps["network"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|h| h.as_str())
        .collect();
    assert_eq!(network, ["api.notion.com", "www.notion.so"]);
    assert!(!caps.contains_key("exec"));
    let ids_of = |key: &str| -> Vec<String> {
        manifest[key]
            .as_array()
            .unwrap()
            .iter()
            .map(|t| t["id"].as_str().unwrap().to_string())
            .collect()
    };
    assert_eq!(ids_of("panels"), ["login", "page", "new-row"]);
    assert_eq!(ids_of("message_actions"), ["save-message"]);
    assert_eq!(caps["workspace_read"][0].as_str(), Some("messages:read"));
    assert_eq!(
        manifest["message_actions"][0]["title"].as_str(),
        Some("Save to Notion")
    );
    let token = manifest["settings"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["key"].as_str() == Some("token"))
        .expect("a token setting");
    assert_eq!(token["type"].as_str(), Some("secret"));
    assert_eq!(manifest["slash"][0]["name"].as_str(), Some("/notion"));
    let activation: Vec<_> = manifest["activation"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|a| a.as_str())
        .collect();
    for wanted in [
        "render:notion",
        "slash:/notion",
        "message_action:save-message",
    ] {
        assert!(activation.contains(&wanted), "{wanted}");
    }
    let patterns = manifest["renderers"][0]["patterns"].as_array().unwrap();
    assert!(
        patterns
            .iter()
            .all(|p| !p.as_str().unwrap().contains("notion.site"))
    );
    let _ = host_signed_out();
}

// Link parsing.

fn target(id: &str, host: &str) -> Option<Target> {
    Some(Target {
        id: id.into(),
        host: host.into(),
    })
}

#[test]
fn parses_page_links_in_every_form() {
    let hex = "5f1c3a2b7d4e4a9b8c1d2e3f4a5b6c7d";
    for (url, host) in [
        (PAGE_URL, "www.notion.so"),
        (&format!("https://www.notion.so/{hex}"), "www.notion.so"),
        (&format!("https://notion.so/{hex}"), "notion.so"),
        (
            &format!("https://www.notion.so/myws/{hex}?pvs=4"),
            "www.notion.so",
        ),
        (
            &format!("https://www.notion.so/myws/Road-map-{hex}#block"),
            "www.notion.so",
        ),
        (&format!("https://www.notion.so/{PAGE_ID}"), "www.notion.so"),
        (
            &format!("https://www.notion.so/Roadmap-{PAGE_ID}"),
            "www.notion.so",
        ),
        (
            &format!("https://www.notion.so/ws/db?v=aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa&p={hex}&pm=s"),
            "www.notion.so",
        ),
        (
            &format!("HTTPS://WWW.NOTION.SO/{hex}").replace("HTTPS", "https"),
            "www.notion.so",
        ),
    ] {
        assert_eq!(target::parse(url), target(PAGE_ID, host), "{url}");
    }
}

#[test]
fn rejects_what_is_not_a_page() {
    let hex = "5f1c3a2b7d4e4a9b8c1d2e3f4a5b6c7d";
    for url in [
        // A database view alone is not a page.
        &format!("https://www.notion.so/ws/{hex}?v=aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"),
        "https://www.notion.so/",
        "https://www.notion.so/ws",
        "https://www.notion.so/ws/not-an-id",
        "https://www.notion.so/ws/zzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzz",
        "https://evil.example/5f1c3a2b7d4e4a9b8c1d2e3f4a5b6c7d",
        "https://www.notion.so.evil.example/5f1c3a2b7d4e4a9b8c1d2e3f4a5b6c7d",
        "https://acme.notion.site/5f1c3a2b7d4e4a9b8c1d2e3f4a5b6c7d",
        "ftp://www.notion.so/5f1c3a2b7d4e4a9b8c1d2e3f4a5b6c7d",
        "https://www.notion.so/a/b/5f1c3a2b7d4e4a9b8c1d2e3f4a5b6c7d",
        "not a url",
        "",
    ] {
        assert_eq!(target::parse(url), None, "{url}");
    }
    let long = format!("https://www.notion.so/{}", "a".repeat(3_000));
    assert_eq!(target::parse(&long), None);
}

#[test]
fn ids_are_normalised_to_dashed_lowercase() {
    assert_eq!(
        target::normalize("5F1C3A2B7D4E4A9B8C1D2E3F4A5B6C7D").as_deref(),
        Some(PAGE_ID)
    );
    assert_eq!(target::normalize(PAGE_ID).as_deref(), Some(PAGE_ID));
    assert_eq!(
        target::normalize("5f1c3a2b-7d4e4a9b-8c1d-2e3f4a5b6c7d"),
        None
    );
    assert_eq!(target::normalize("../../users"), None);
}

// Cards.

#[test]
fn a_page_card_shows_icon_title_edit_time_and_editor() {
    let fake = host();
    let calls = with_routes(&fake);
    let rendered = render_in(&fake, PAGE_URL);
    let tree = &rendered.tree;
    assert_text(tree, "Page");
    assert_text(tree, "\u{1F4D8} Roadmap");
    assert_text(tree, "Edited 3 hours ago by Marta Vidal");
    assert!(chips(tree).is_empty());
    let buttons = buttons(tree);
    assert!(buttons.iter().any(|(id, _)| *id == ids::open(PAGE_URL)));
    assert!(buttons.iter().any(|(_, l)| l == "Open panel"));
    assert_eq!(rendered.cache_seconds, 60);
    // One page read, one user read, with the pinned headers.
    let calls = calls.borrow();
    let paths: Vec<_> = calls.iter().map(path_of).collect();
    assert_eq!(
        paths,
        [format!("/pages/{PAGE_ID}"), format!("/users/{USER_ID}")]
    );
    for request in calls.iter() {
        assert_eq!(
            header(request, "authorization"),
            Some("Bearer ntn_test_token")
        );
        assert_eq!(header(request, "notion-version"), Some("2022-06-28"));
        assert!(request.url.starts_with("https://api.notion.com/v1/"));
    }
}

/// A page whose properties are named so that the alphabet alone would pick
/// the wrong four.
fn busy_row() -> Value {
    json!({
        "object": "page",
        "parent": { "type": "database_id", "database_id": DB_ID },
        "properties": {
            "Name": { "type": "title", "title": [{ "plain_text": "Busy" }] },
            "Aaa points": { "type": "number", "number": 3 },
            "Bbb done": { "type": "checkbox", "checkbox": true },
            "Tags": { "type": "multi_select", "multi_select": [{ "name": "x" }] },
            "Zed state": { "type": "status", "status": { "name": "Open" } },
            "beta kind": { "type": "select", "select": { "name": "Bug" } },
            "Alpha area": { "type": "select", "select": { "name": "Core" } },
            "Who": { "type": "people", "people": [{ "name": "Ana" }] },
            "When": { "type": "date", "date": { "start": "2026-12-21", "end": null } },
        }
    })
}

#[test]
fn chips_prefer_status_select_people_date_then_the_rest_alphabetically() {
    let _fake = host();
    let page = busy_row();
    let names = |max| -> Vec<String> {
        page::properties_with(&page, max, page::chip_value)
            .into_iter()
            .map(|(name, _)| name)
            .collect()
    };
    assert_eq!(names(4), ["Zed state", "Alpha area", "beta kind", "Who"]);
    assert_eq!(
        names(30),
        [
            "Zed state",
            "Alpha area",
            "beta kind",
            "Who",
            "When",
            "Aaa points",
            "Bbb done",
            "Tags"
        ]
    );
}

#[test]
fn a_database_row_card_shows_up_to_four_property_chips() {
    let fake = host();
    with_routes(&fake);
    let tree = render_in(&fake, ROW_URL).tree;
    assert_text(&tree, "Database row");
    assert_text(&tree, "Fix sync");
    let chips = chips(&tree);
    assert_eq!(chips.len(), 4, "{chips:?}");
    let known = [
        "Status: In progress",
        "Priority: High",
        "Tags: backend, sync",
        "Owner: Marta Vidal",
        "Due: 2026-12-20",
        "Done: No",
        "Points: 5",
    ];
    for chip in &chips {
        assert!(known.contains(&chip.as_str()), "{chip}");
    }
    // A rich text property is not a chip.
    assert!(chips.iter().all(|c| !c.starts_with("Notes")));
}

#[test]
fn the_editor_name_falls_back_when_the_user_read_is_forbidden() {
    let fake = host();
    on_api(&fake, |request| {
        if path_of(request).starts_with("/users/") {
            reply(403, ERROR_401)
        } else {
            routes(request)
        }
    });
    let tree = render_in(&fake, PAGE_URL).tree;
    assert_text(&tree, "Edited 3 hours ago");
}

#[test]
fn a_page_without_an_icon_or_title_still_renders() {
    let fake = host();
    on_api(&fake, |_| {
        reply(
            200,
            r#"{"object":"page","id":"5f1c3a2b-7d4e-4a9b-8c1d-2e3f4a5b6c7d","properties":{}}"#,
        )
    });
    let tree = render_in(&fake, PAGE_URL).tree;
    assert_text(&tree, "Untitled");
}

#[test]
fn something_that_is_not_a_page_is_not_found() {
    let fake = host();
    on_api(&fake, |_| reply(200, r#"{"object":"list"}"#));
    let tree = render_in(&fake, PAGE_URL).tree;
    assert_text(&tree, &strings::t("not-found-text"));
}

// Failures.

#[test]
fn a_401_asks_for_a_token_and_the_sign_in_button_is_there() {
    let fake = host();
    on_api(&fake, |_| reply(401, ERROR_401));
    let rendered = render_in(&fake, PAGE_URL);
    assert_text(&rendered.tree, "Notion needs an integration token");
    assert!(
        buttons(&rendered.tree)
            .iter()
            .any(|(id, _)| id == ids::SIGN_IN)
    );
    assert_eq!(rendered.cache_seconds, 30);
}

#[test]
fn without_a_token_nothing_is_sent() {
    let fake = host_signed_out();
    let calls = with_routes(&fake);
    let tree = render_in(&fake, PAGE_URL).tree;
    assert_text(&tree, "Notion needs an integration token");
    assert!(calls.borrow().is_empty());
}

#[test]
fn a_404_says_to_share_the_page_with_the_integration() {
    let fake = host();
    on_api(&fake, |_| reply(404, ERROR_404));
    let tree = render_in(&fake, PAGE_URL).tree;
    assert_text(&tree, "Notion cannot show this page");
    assert!(
        texts(&tree)
            .iter()
            .any(|t| t.contains("not shared with your integration"))
    );
}

#[test]
fn a_429_shows_retry_after_and_does_not_retry() {
    let fake = host();
    let calls = on_api(&fake, |_| {
        Ok(Response {
            status: 429,
            headers: vec![("Retry-After".into(), "30".into())],
            body: ERROR_429.as_bytes().to_vec(),
        })
    });
    let tree = render_in(&fake, PAGE_URL).tree;
    assert_text(&tree, "Too many requests, try again in 30 seconds");
    assert_eq!(calls.borrow().len(), 1);
}

#[test]
fn a_429_without_retry_after_says_a_minute() {
    let fake = host();
    on_api(&fake, |_| reply(429, ERROR_429));
    let tree = render_in(&fake, PAGE_URL).tree;
    assert_text(&tree, "Too many requests, try again in a minute");
}

#[test]
fn offline_shows_a_retry() {
    let fake = host();
    on_api(&fake, |_| Err(Error::Offline));
    let tree = render_in(&fake, PAGE_URL).tree;
    assert_text(&tree, &strings::t("offline"));
    assert!(
        buttons(&tree)
            .iter()
            .any(|(id, _)| id.starts_with("retry|"))
    );
}

#[test]
fn a_body_that_is_not_json_is_a_failed_preview() {
    let fake = host();
    on_api(&fake, |_| reply(200, "<html>oops</html>"));
    let tree = render_in(&fake, PAGE_URL).tree;
    assert_text(&tree, &strings::t("failed"));
}

#[test]
fn a_server_error_is_a_failed_preview() {
    let fake = host();
    on_api(&fake, |_| reply(500, ""));
    let tree = render_in(&fake, PAGE_URL).tree;
    assert_text(&tree, &strings::t("failed"));
}

#[test]
fn a_render_for_another_renderer_or_link_is_refused_safely() {
    let fake = host();
    let calls = with_routes(&fake);
    fake.set_invocation(Invocation::Background);
    assert!(matches!(
        NotionPreviewer::render(VIEW.into(), "other".into(), PAGE_URL.into(), context()),
        Err(Error::NotFound)
    ));
    let tree = render_in(&fake, "https://www.notion.so/ws/nothing").tree;
    assert_text(&tree, "Cannot preview this link");
    assert!(calls.borrow().is_empty());
}

#[test]
fn retry_loads_the_card_again_in_place() {
    let fake = host();
    fake.set_invocation(Invocation::UserAction);
    with_routes(&fake);
    click(VIEW, &ids::retry(PAGE_URL));
    assert_text(&last_update(&fake), "\u{1F4D8} Roadmap");
}

// Sign-in panel.

fn buttons_of(fake: &FakeHost, panel: &str) -> Vec<String> {
    buttons(&opened(fake, panel).1)
        .into_iter()
        .map(|(id, _)| id)
        .collect()
}

#[test]
fn the_sign_in_button_explains_settings_and_sends_nothing() {
    let fake = host_signed_out();
    fake.set_invocation(Invocation::UserAction);
    let calls = with_routes(&fake);
    click(VIEW, ids::SIGN_IN);
    let (_, tree) = opened(&fake, "login");
    assert!(calls.borrow().is_empty());
    // The token is a secret setting, not a field of the panel.
    assert!(
        tree.nodes
            .iter()
            .all(|n| !matches!(n.kind, NodeKind::Input(_) | NodeKind::Textarea(_)))
    );
    assert!(
        texts(&tree)
            .iter()
            .any(|t| t.contains("Settings") && t.contains("Notion"))
    );
    let ids = buttons_of(&fake, "login");
    assert!(ids.contains(&ids::LOGIN_TOKEN_PAGE.to_string()), "{ids:?}");
    assert!(ids.contains(&ids::LOGIN_CHECK.to_string()), "{ids:?}");
}

#[test]
fn the_integrations_button_opens_notions_page() {
    let fake = host_signed_out();
    fake.set_invocation(Invocation::UserAction);
    with_routes(&fake);
    click(VIEW, ids::SIGN_IN);
    let (view, _) = opened(&fake, "login");
    click(&view, ids::LOGIN_TOKEN_PAGE);
    assert!(
        fake.ui_calls()
            .iter()
            .any(|call| matches!(call, UiCall::OpenUrl { url } if url == panel::TOKEN_URL))
    );
}

#[test]
fn checking_a_saved_token_proves_it_with_notion() {
    let fake = host_signed_out();
    fake.set_invocation(Invocation::UserAction);
    let calls = with_routes(&fake);
    click(VIEW, ids::SIGN_IN);
    let (view, _) = opened(&fake, "login");
    secrets::secret_set(api::TOKEN_SECRET, "  ntn_new_token  ").unwrap();
    click(&view, ids::LOGIN_CHECK);
    let calls = calls.borrow();
    assert_eq!(calls.len(), 1);
    assert_eq!(path_of(&calls[0]), "/users/me");
    assert_eq!(
        header(&calls[0], "authorization"),
        Some("Bearer ntn_new_token")
    );
    drop(calls);
    assert_text(&last_update(&fake), "Signed in as Parla bot");
}

#[test]
fn checking_without_a_token_asks_for_it_in_settings_without_a_request() {
    let fake = host_signed_out();
    fake.set_invocation(Invocation::UserAction);
    let calls = with_routes(&fake);
    click(VIEW, ids::SIGN_IN);
    let (view, _) = opened(&fake, "login");
    click(&view, ids::LOGIN_CHECK);
    assert!(calls.borrow().is_empty());
    assert_text(&last_update(&fake), &strings::t("login-missing"));
}

#[test]
fn checking_a_rejected_token_says_so_and_keeps_the_check_button() {
    let fake = host();
    fake.set_invocation(Invocation::UserAction);
    on_api(&fake, |_| reply(401, ERROR_401));
    click(VIEW, ids::SIGN_IN);
    let (view, _) = opened(&fake, "login");
    click(&view, ids::LOGIN_CHECK);
    let tree = last_update(&fake);
    assert_text(&tree, "Notion did not accept this token.");
    assert!(buttons(&tree).iter().any(|(id, _)| id == ids::LOGIN_CHECK));
}

#[test]
fn a_401_with_a_stored_token_shows_the_login_panel_with_the_rejection() {
    let fake = host();
    fake.set_invocation(Invocation::UserAction);
    on_api(&fake, |_| reply(401, ERROR_401));
    click(VIEW, ids::SIGN_IN);
    let (_, tree) = opened(&fake, "login");
    assert_text(&tree, "Notion did not accept this token.");
    assert_no_text(&tree, &strings::t("login-signed-in-title"));
    let ids = buttons_of(&fake, "login");
    assert!(ids.contains(&ids::LOGIN_TOKEN_PAGE.to_string()), "{ids:?}");
    assert!(ids.contains(&ids::LOGIN_CHECK.to_string()), "{ids:?}");
}

#[test]
fn a_stored_token_that_works_opens_the_signed_in_panel() {
    let fake = host();
    fake.set_invocation(Invocation::UserAction);
    with_routes(&fake);
    click(VIEW, ids::SIGN_IN);
    let (_, tree) = opened(&fake, "login");
    assert_text(&tree, "Signed in as Parla bot");
}

// The page panel.

#[test]
fn the_panel_shows_the_page_with_its_blocks_and_reads_fifty() {
    let fake = host();
    let (_, calls) = page_panel(&fake);
    let tree = last_update(&fake);
    assert_text(&tree, "\u{1F4D8} Roadmap");
    assert_text(&tree, "Goals");
    assert_text(&tree, "Q1");
    assert_text(&tree, "Ship the plugin.");
    assert_text(&tree, "\u{2022} first");
    assert_text(&tree, "1. one");
    assert_text(&tree, "2. two");
    assert_text(&tree, "\u{2713} write tests");
    assert_text(&tree, "\u{25a1} ship it");
    assert_text(&tree, "> less is more");
    assert!(
        tree.nodes
            .iter()
            .any(|n| matches!(&n.kind, NodeKind::Code(c) if c.text == "let x = 1;"))
    );
    assert_text(&tree, "Unsupported block: image");
    assert_text(&tree, &strings::t("more-blocks"));
    let labels: Vec<_> = buttons(&tree).into_iter().map(|(_, l)| l).collect();
    assert!(labels.contains(&"Refresh".to_string()), "{labels:?}");
    assert!(labels.contains(&"Open in Notion".to_string()));
    let calls = calls.borrow();
    let children = calls
        .iter()
        .map(path_of)
        .find(|p| p.starts_with("/blocks/"))
        .expect("blocks were read");
    assert_eq!(children, format!("/blocks/{PAGE_ID}/children?page_size=50"));
}

#[test]
fn a_row_panel_lists_its_properties() {
    let fake = host();
    fake.set_invocation(Invocation::UserAction);
    with_routes(&fake);
    click(VIEW, &ids::panel(ROW_URL));
    let tree = last_update(&fake);
    assert_text(&tree, "Status: In progress");
    assert_text(&tree, "Notes: see thread");
    assert_text(&tree, "Points: 5");
    assert_text(&tree, &strings::t("no-content"));
}

#[test]
fn refresh_reads_the_page_again() {
    let fake = host();
    let (view, calls) = page_panel(&fake);
    let before = calls.borrow().len();
    click(&view, ids::PAGE_REFRESH);
    assert!(calls.borrow().len() > before);
    NotionPreviewer::view_event(view.clone(), Event::Refresh).unwrap();
}

#[test]
fn a_page_panel_that_fails_shows_the_reason_and_retry() {
    let fake = host();
    fake.set_invocation(Invocation::UserAction);
    on_api(&fake, |_| reply(404, ERROR_404));
    click(VIEW, &ids::panel(PAGE_URL));
    let tree = last_update(&fake);
    assert_text(&tree, "Notion cannot show this page");
    assert!(buttons(&tree).iter().any(|(id, _)| id == ids::PAGE_REFRESH));
}

#[test]
fn open_clicks_only_open_notion_links() {
    let fake = host();
    fake.set_invocation(Invocation::UserAction);
    click(VIEW, &ids::open("https://evil.example/x"));
    click(VIEW, &ids::open(PAGE_URL));
    let opened_urls: Vec<_> = fake
        .ui_calls()
        .into_iter()
        .filter_map(|call| match call {
            UiCall::OpenUrl { url } => Some(url),
            _ => None,
        })
        .collect();
    assert_eq!(opened_urls, [PAGE_URL.to_string()]);
}

// Comment, with its confirmation.

#[test]
fn a_comment_asks_first_and_posts_on_the_second_press() {
    let fake = host();
    let (view, calls) = page_panel(&fake);
    let write = ids::Write::Comment;
    let fields = || vec![(ids::COMMENT_BODY, text("Looks good"))];
    press(&view, &write.form(), fields(), &write.ask());
    assert!(posts(&calls).is_empty(), "the first press sends nothing");
    let slot = last_patch(&fake, &write.slot());
    let callouts = callouts(&slot);
    assert_eq!(callouts.len(), 1);
    assert!(callouts[0].1.contains("Roadmap"), "{callouts:?}");
    assert_eq!(
        field(&slot, ids::COMMENT_BODY).as_deref(),
        Some("Looks good")
    );
    press(&view, &write.confirm_form(), fields(), &write.go());
    let sent = posts(&calls);
    assert_eq!(sent.len(), 1);
    assert_eq!(path_of(&sent[0]), "/comments");
    assert_eq!(
        body_of(&sent[0]),
        json!({
            "parent": { "page_id": PAGE_ID },
            "rich_text": [{ "type": "text", "text": { "content": "Looks good" } }],
        })
    );
    assert_eq!(
        header(&sent[0], "authorization"),
        Some("Bearer ntn_test_token")
    );
    // The slot is emptied and the page read again.
    assert!(
        fake.toasts()
            .iter()
            .any(|(text, _)| text == "Comment posted")
    );
}

#[test]
fn keep_editing_goes_back_to_the_form_with_the_text_kept() {
    let fake = host();
    let (view, calls) = page_panel(&fake);
    let write = ids::Write::Comment;
    let fields = || vec![(ids::COMMENT_BODY, text("Draft text"))];
    press(&view, &write.form(), fields(), &write.ask());
    press(&view, &write.confirm_form(), fields(), &write.back());
    let slot = last_patch(&fake, &write.slot());
    assert_eq!(
        field(&slot, ids::COMMENT_BODY).as_deref(),
        Some("Draft text")
    );
    assert!(callouts(&slot).is_empty());
    assert!(posts(&calls).is_empty());
}

#[test]
fn an_empty_or_too_long_comment_is_not_asked_about() {
    let fake = host();
    let (view, calls) = page_panel(&fake);
    let write = ids::Write::Comment;
    press(
        &view,
        &write.form(),
        vec![(ids::COMMENT_BODY, text("  "))],
        &write.ask(),
    );
    assert_text(&last_patch(&fake, &write.slot()), "Write a comment first");
    let long = "x".repeat(2_001);
    press(
        &view,
        &write.form(),
        vec![(ids::COMMENT_BODY, text(&long))],
        &write.ask(),
    );
    assert_text(
        &last_patch(&fake, &write.slot()),
        &strings::t("comment-too-long"),
    );
    assert!(posts(&calls).is_empty());
}

#[test]
fn a_failed_comment_keeps_the_text_and_shows_the_reason() {
    let fake = host();
    fake.set_invocation(Invocation::UserAction);
    on_api(&fake, |request| {
        if is_post(request) {
            reply(400, ERROR_400)
        } else {
            routes(request)
        }
    });
    click(VIEW, &ids::panel(PAGE_URL));
    let (view, _) = opened(&fake, "page");
    let write = ids::Write::Comment;
    let fields = || vec![(ids::COMMENT_BODY, text("Hello"))];
    press(&view, &write.form(), fields(), &write.ask());
    press(&view, &write.confirm_form(), fields(), &write.go());
    let slot = last_patch(&fake, &write.slot());
    assert_eq!(field(&slot, ids::COMMENT_BODY).as_deref(), Some("Hello"));
    assert_text(&slot, "Status is expected to be status.");
}

#[test]
fn a_second_press_without_a_question_is_ignored_for_other_buttons() {
    let fake = host();
    let (view, calls) = page_panel(&fake);
    let write = ids::Write::Comment;
    // The confirmation form with the "ask" button name must not write.
    press(
        &view,
        &write.confirm_form(),
        vec![(ids::COMMENT_BODY, text("x"))],
        &write.ask(),
    );
    assert!(posts(&calls).is_empty());
}

// Save a message as a new row.

#[test]
fn the_message_action_lists_databases_and_prefills_the_form() {
    let fake = host();
    let calls = with_routes(&fake);
    let view = message_action(
        &fake,
        "Fix login\nSteps: open it",
        "https://chat.example/m/1",
    );
    let _ = view;
    let (_, tree) = opened(&fake, "new-row");
    assert_eq!(field(&tree, ids::NEW_TITLE).as_deref(), Some("Fix login"));
    assert!(
        field(&tree, ids::NEW_BODY)
            .unwrap()
            .contains("Steps: open it")
    );
    let selects: Vec<_> = tree
        .nodes
        .iter()
        .filter_map(|n| match &n.kind {
            NodeKind::Select(s) => Some(
                s.options
                    .iter()
                    .map(|o| o.label.clone())
                    .collect::<Vec<_>>(),
            ),
            _ => None,
        })
        .collect();
    assert_eq!(selects, [vec!["Tasks".to_string(), "Notes".to_string()]]);
    let calls = calls.borrow();
    assert_eq!(calls.len(), 1);
    assert_eq!(path_of(&calls[0]), "/search");
    assert_eq!(
        body_of(&calls[0]),
        json!({ "filter": { "property": "object", "value": "database" }, "page_size": 50 })
    );
}

#[test]
fn saving_a_message_asks_first_then_creates_the_row_with_title_link_and_body() {
    let fake = host();
    let calls = with_routes(&fake);
    let view = message_action(&fake, "Buy milk\nand eggs", "https://chat.example/m/1");
    let write = ids::Write::NewRow;
    press(
        &view,
        &write.form(),
        new_fields(DB_ID, "Buy milk", "Buy milk\nand eggs"),
        &write.ask(),
    );
    assert!(posts(&calls).is_empty(), "the first press sends nothing");
    assert!(
        callouts(&last_patch(&fake, &write.slot()))
            .iter()
            .any(|(_, text)| text.contains("Tasks"))
    );
    press(
        &view,
        &write.confirm_form(),
        new_fields(DB_ID, "Buy milk", "Buy milk\nand eggs"),
        &write.go(),
    );
    let sent = posts(&calls);
    assert_eq!(sent.len(), 1);
    assert_eq!(path_of(&sent[0]), "/pages");
    let body = body_of(&sent[0]);
    assert_eq!(body["parent"], json!({ "database_id": DB_ID }));
    assert_eq!(
        body["properties"]["Name"],
        json!({ "title": [{ "type": "text", "text": { "content": "Buy milk" } }] })
    );
    assert_eq!(
        body["properties"]["Source"],
        json!({ "url": "https://chat.example/m/1" })
    );
    assert_eq!(body["children"][0]["type"], "paragraph");
    assert_eq!(
        body["children"][0]["paragraph"]["rich_text"][0]["text"]["content"],
        "Buy milk\nand eggs"
    );
    // The schema was read before the write.
    assert!(
        calls
            .borrow()
            .iter()
            .any(|r| path_of(r) == format!("/databases/{DB_ID}"))
    );
    let tree = last_update(&fake);
    assert_text(&tree, "Row created");
    assert_text(&tree, "Created \"Buy milk\".");
    // A message action has no composer: the link is shown.
    assert_text(
        &tree,
        "https://www.notion.so/Buy-milk-f0f0f0f0111142228333444455556666",
    );
    assert_no_text(&tree, &strings::t("new-inserted"));
}

#[test]
fn a_database_without_a_url_property_gets_only_the_title() {
    let fake = host();
    let calls = with_routes(&fake);
    let view = message_action(&fake, "Idea", "https://chat.example/m/2");
    let write = ids::Write::NewRow;
    let fields = || new_fields(DB_BARE_ID, "Idea", "");
    press(&view, &write.form(), fields(), &write.ask());
    press(&view, &write.confirm_form(), fields(), &write.go());
    let body = body_of(&posts(&calls)[0]);
    let keys: Vec<_> = body["properties"]
        .as_object()
        .unwrap()
        .keys()
        .cloned()
        .collect();
    assert_eq!(keys, ["Title"]);
    assert!(body.get("children").is_none());
}

#[test]
fn a_changed_database_is_asked_again_before_it_is_written() {
    let fake = host();
    let calls = with_routes(&fake);
    let view = message_action(&fake, "Idea", "");
    let write = ids::Write::NewRow;
    press(
        &view,
        &write.form(),
        new_fields(DB_ID, "Idea", ""),
        &write.ask(),
    );
    press(
        &view,
        &write.confirm_form(),
        new_fields(DB_BARE_ID, "Idea", ""),
        &write.go(),
    );
    assert!(
        posts(&calls).is_empty(),
        "a database that was not confirmed was written"
    );
    assert!(
        callouts(&last_patch(&fake, &write.slot()))
            .iter()
            .any(|(_, text)| text.contains("Notes"))
    );
    press(
        &view,
        &write.confirm_form(),
        new_fields(DB_BARE_ID, "Idea", ""),
        &write.go(),
    );
    assert_eq!(posts(&calls).len(), 1);
}

#[test]
fn a_row_needs_a_title_and_a_listed_database() {
    let fake = host();
    let calls = with_routes(&fake);
    let view = message_action(&fake, "Idea", "");
    let write = ids::Write::NewRow;
    press(
        &view,
        &write.form(),
        new_fields(DB_ID, "   ", ""),
        &write.ask(),
    );
    assert_text(&last_patch(&fake, &write.slot()), "Write a title first");
    press(
        &view,
        &write.form(),
        new_fields("00000000-0000-4000-8000-000000000000", "Idea", ""),
        &write.ask(),
    );
    assert_text(&last_patch(&fake, &write.slot()), "Pick a database first");
    assert!(posts(&calls).is_empty());
}

#[test]
fn a_refused_row_shows_notions_message_and_keeps_the_text() {
    let fake = host();
    fake.set_invocation(Invocation::UserAction);
    on_api(&fake, |request| {
        if is_post(request) && path_of(request) == "/pages" {
            reply(400, ERROR_400)
        } else {
            routes(request)
        }
    });
    let view = message_action(&fake, "Idea", "");
    let write = ids::Write::NewRow;
    let fields = || new_fields(DB_ID, "Idea", "");
    press(&view, &write.form(), fields(), &write.ask());
    press(&view, &write.confirm_form(), fields(), &write.go());
    let slot = last_patch(&fake, &write.slot());
    assert_eq!(field(&slot, ids::NEW_TITLE).as_deref(), Some("Idea"));
    assert_text(&slot, "Status is expected to be status.");
}

#[test]
fn a_message_action_without_a_token_opens_the_sign_in_panel() {
    let fake = host_signed_out();
    fake.set_invocation(Invocation::UserAction);
    let calls = with_routes(&fake);
    NotionPreviewer::view_event(
        VIEW.into(),
        Event::Submit(SubmitEvent {
            form: ids::MESSAGE_ACTION_FORM.into(),
            values: vec![(
                ids::MESSAGE_ACTION_ID.into(),
                text(ids::SAVE_MESSAGE_ACTION),
            )],
        }),
    )
    .unwrap();
    opened(&fake, "login");
    assert!(calls.borrow().is_empty());
}

#[test]
fn no_databases_shared_says_so() {
    let fake = host();
    on_api(&fake, |request| {
        if path_of(request) == "/search" {
            reply(200, r#"{"results":[],"has_more":false}"#)
        } else {
            routes(request)
        }
    });
    message_action(&fake, "Idea", "");
    let (_, tree) = opened(&fake, "new-row");
    assert_text(&tree, &strings::t("new-no-databases"));
}

#[test]
fn the_message_action_is_exported_for_save_message_only() {
    let fake = host_signed_out();
    fake.set_invocation(Invocation::UserAction);
    let message = || parla_client_plugin_sdk::types::MessageRef {
        conversation: "c1".into(),
        message: "m1".into(),
    };
    assert!(NotionPreviewer::message_action("save-message".into(), message(), context()).is_ok());
    assert!(matches!(
        NotionPreviewer::message_action("other".into(), message(), context()),
        Err(Error::NotFound)
    ));
}

// The slash command.

fn run_slash_with(fake: &FakeHost, args: &str) {
    fake.set_invocation(Invocation::UserAction);
    NotionPreviewer::run_slash(VIEW.into(), "/notion".into(), args.into(), context()).unwrap();
}

#[test]
fn the_slash_command_reads_the_draft_and_inserts_the_new_link() {
    let fake = host();
    fake.set_draft("Buy milk\nand eggs");
    let calls = with_routes(&fake);
    run_slash_with(&fake, "");
    let (view, tree) = opened(&fake, "new-row");
    assert_eq!(field(&tree, ids::NEW_TITLE).as_deref(), Some("Buy milk"));
    let write = ids::Write::NewRow;
    let fields = || new_fields(DB_ID, "Buy milk", "Buy milk\nand eggs");
    press(&view, &write.form(), fields(), &write.ask());
    assert!(posts(&calls).is_empty());
    press(&view, &write.confirm_form(), fields(), &write.go());
    assert_eq!(posts(&calls).len(), 1);
    let url = "https://www.notion.so/Buy-milk-f0f0f0f0111142228333444455556666";
    assert!(fake.draft().unwrap().ends_with(url), "{:?}", fake.draft());
    assert_text(&last_update(&fake), &strings::t("new-inserted"));
}

#[test]
fn the_slash_command_text_wins_over_the_draft() {
    let fake = host();
    fake.set_draft("old draft");
    with_routes(&fake);
    run_slash_with(&fake, "  Ship it  ");
    let (_, tree) = opened(&fake, "new-row");
    assert_eq!(field(&tree, ids::NEW_TITLE).as_deref(), Some("Ship it"));
}

#[test]
fn without_a_composer_the_page_link_is_shown_instead() {
    let fake = host();
    // No draft: the composer calls are unsupported.
    let calls = with_routes(&fake);
    run_slash_with(&fake, "Plan the week");
    let (view, _) = opened(&fake, "new-row");
    let write = ids::Write::NewRow;
    let fields = || new_fields(DB_ID, "Plan the week", "");
    press(&view, &write.form(), fields(), &write.ask());
    press(&view, &write.confirm_form(), fields(), &write.go());
    assert_eq!(posts(&calls).len(), 1);
    let tree = last_update(&fake);
    assert_text(
        &tree,
        "https://www.notion.so/Buy-milk-f0f0f0f0111142228333444455556666",
    );
    assert_no_text(&tree, &strings::t("new-inserted"));
}

#[test]
fn the_slash_command_without_a_token_opens_sign_in_and_other_names_are_refused() {
    let fake = host_signed_out();
    fake.set_draft("Anything");
    run_slash_with(&fake, "");
    opened(&fake, "login");
    assert!(matches!(
        NotionPreviewer::run_slash(VIEW.into(), "/other".into(), String::new(), context()),
        Err(Error::NotFound)
    ));
}

// Bounded memory.

#[test]
fn the_user_name_cache_is_bounded_and_least_recently_used() {
    let fake = host();
    let calls = on_api(&fake, |request| {
        let id = path_of(request).trim_start_matches("/users/").to_string();
        reply(
            200,
            &json!({ "object": "user", "id": id, "name": format!("User {id}") }).to_string(),
        )
    });
    let id = |n: u32| format!("00000000-0000-4000-8000-{n:012x}");
    for n in 0..64 {
        assert!(api::user_name(&id(n)).is_some());
    }
    assert_eq!(calls.borrow().len(), 64);
    // All 64 are kept.
    for n in 0..64 {
        api::user_name(&id(n));
    }
    assert_eq!(calls.borrow().len(), 64);
    // One more pushes out the least recently used (id 0 was used first of
    // the second pass, so id 0 goes).
    api::user_name(&id(64));
    assert_eq!(calls.borrow().len(), 65);
    api::user_name(&id(63));
    assert_eq!(calls.borrow().len(), 65);
    api::user_name(&id(0));
    assert_eq!(calls.borrow().len(), 66);
}

#[test]
fn a_new_token_forgets_the_cached_names() {
    let fake = host();
    let calls = with_routes(&fake);
    assert_eq!(api::user_name(USER_ID).as_deref(), Some("Marta Vidal"));
    assert_eq!(api::user_name(USER_ID).as_deref(), Some("Marta Vidal"));
    assert_eq!(calls.borrow().len(), 1);
    secrets::secret_set(api::TOKEN_SECRET, "ntn_other").unwrap();
    api::user_name(USER_ID);
    assert_eq!(calls.borrow().len(), 2);
}

#[test]
fn a_user_id_that_is_not_an_id_is_never_sent() {
    let fake = host();
    let calls = with_routes(&fake);
    assert_eq!(api::user_name("../../users/me"), None);
    assert_eq!(api::user_name(""), None);
    assert!(calls.borrow().is_empty());
}
