use std::cell::RefCell;
use std::rc::Rc;

use parla_client_plugin_sdk::Error;
use parla_client_plugin_sdk::host::http::{Method, Request, Response};
use parla_client_plugin_sdk::host::secrets;
use parla_client_plugin_sdk::host::settings::SettingValue;
use parla_client_plugin_sdk::renderer::Rendered;
use parla_client_plugin_sdk::testing::{FakeHost, Invocation, UiCall};
use parla_client_plugin_sdk::types::Context;
use parla_client_plugin_sdk::view::{
    self, Event, FieldValue, NodeKind, SubmitEvent, Tone, ViewTree,
};

use super::*;
use crate::api::Failure;

const MANIFEST: &str = include_str!("../plugin.toml");
const ISSUE: &str = include_str!("../tests/fixtures/issue.json");
const ISSUE_DONE: &str = include_str!("../tests/fixtures/issue-done.json");
const MYSELF: &str = include_str!("../tests/fixtures/myself.json");
const TRANSITIONS: &str = include_str!("../tests/fixtures/transitions.json");
const PROJECTS: &str = include_str!("../tests/fixtures/projects.json");
const ISSUE_TYPES: &str = include_str!("../tests/fixtures/issuetypes.json");
const CREATED: &str = include_str!("../tests/fixtures/created.json");

const VIEW: &str = "link-1";
const SITE: &str = "northwind.atlassian.net";
const EMAIL: &str = "ana@northwind.test";
const TOKEN: &str = "tok-1234-secret";
const URL: &str = "https://northwind.atlassian.net/browse/PLAT-214";
const URL_DONE: &str = "https://northwind.atlassian.net/browse/PLAT-101";
const URL_OTHER: &str = "https://contoso.atlassian.net/browse/OPS-7";

type Calls = Rc<RefCell<Vec<Request>>>;

fn host_signed_out() -> FakeHost {
    let fake = FakeHost::from_manifest(MANIFEST);
    fake.add_view(VIEW);
    load_catalog_text(&fake, include_str!("../i18n/en.ftl"));
    api::clear_cache();
    VIEWS.with(|views| *views = Views::default());
    fake
}

fn host() -> FakeHost {
    let fake = host_signed_out();
    sign_in_settings(&fake, SITE, EMAIL, TOKEN);
    fake
}

/// What the user types in Settings.
fn sign_in_settings(fake: &FakeHost, site: &str, email: &str, token: &str) {
    fake.set_setting("site", SettingValue::Text(site.into()));
    fake.set_setting("email", SettingValue::Text(email.into()));
    secrets::secret_set("api_token", token).unwrap();
}

fn load_catalog_text(fake: &FakeHost, ftl: &str) {
    for line in ftl.lines() {
        if line.starts_with('#') {
            continue;
        }
        if let Some((key, value)) = line.split_once(" = ") {
            fake.set_string(key, value);
        }
    }
}

fn ok(body: impl AsRef<[u8]>) -> Result<Response, Error> {
    Ok(Response {
        status: 200,
        headers: Vec::new(),
        body: body.as_ref().to_vec(),
    })
}

fn status(code: u16) -> Result<Response, Error> {
    Ok(Response {
        status: code,
        headers: Vec::new(),
        body: b"{}".to_vec(),
    })
}

/// What Jira returns for the fixtures; every other issue is not found.
fn api_ok(request: &Request) -> Result<Response, Error> {
    assert_eq!(request.method, Method::Get, "{}", request.url);
    let path = request
        .url
        .strip_prefix("https://northwind.atlassian.net")
        .expect("a request to the signed-in site only");
    if path == "/rest/api/3/myself" {
        return ok(MYSELF);
    }
    if path.starts_with("/rest/api/3/issue/PLAT-214?") {
        return ok(ISSUE);
    }
    if path.starts_with("/rest/api/3/issue/PLAT-101?") {
        return ok(ISSUE_DONE);
    }
    status(404)
}

/// Installs `respond` as the network and returns the requests made.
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

fn render_in(fake: &FakeHost, url: &str) -> Rendered {
    fake.set_invocation(Invocation::Background);
    let context = Context {
        workspace: None,
        conversation: None,
        thread: None,
        message: None,
    };
    let rendered = JiraPreviewer::render(VIEW.into(), "jira".into(), url.into(), context)
        .expect("render never fails for a link");
    view::validate(&rendered.tree).expect("a valid tree");
    rendered
}

fn click(fake: &FakeHost, view: &str, id: &str) -> Result<(), Error> {
    fake.set_invocation(Invocation::UserAction);
    JiraPreviewer::view_event(view.into(), Event::Click(id.into()))
}

/// Every string a tree shows.
fn texts(tree: &ViewTree) -> Vec<String> {
    let mut out = Vec::new();
    for node in &tree.nodes {
        match &node.kind {
            NodeKind::Heading(s)
            | NodeKind::Label(s)
            | NodeKind::Caption(s)
            | NodeKind::Chip(s) => out.push(s.clone()),
            NodeKind::Text(spans) => {
                out.push(spans.iter().map(|s| s.text.as_str()).collect::<String>())
            }
            NodeKind::Badge(b) => out.push(b.text.clone()),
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

/// The ids of the buttons of a tree.
fn buttons(tree: &ViewTree) -> Vec<String> {
    tree.nodes
        .iter()
        .filter(|node| matches!(node.kind, NodeKind::Button(_)))
        .filter_map(|node| node.id.clone())
        .collect()
}

fn badge_of(tree: &ViewTree) -> Option<(String, Tone)> {
    tree.nodes.iter().find_map(|node| match &node.kind {
        NodeKind::Badge(b) => Some((b.text.clone(), b.tone)),
        _ => None,
    })
}

fn target() -> Target {
    Target {
        site: SITE.into(),
        key: "PLAT-214".into(),
    }
}

fn last_update(fake: &FakeHost) -> ViewTree {
    fake.ui_calls()
        .into_iter()
        .rev()
        .find_map(|call| match call {
            UiCall::Update { tree, .. } | UiCall::OpenPanel { tree, .. } => Some(tree),
            _ => None,
        })
        .expect("a view was drawn")
}

// Links and sites.

#[test]
fn parse_reads_an_issue_link() {
    assert_eq!(target::parse(URL), Some(target()));
    assert_eq!(
        target::parse("HTTPS://Northwind.Atlassian.NET/browse/plat-214"),
        Some(target())
    );
}

#[test]
fn parse_ignores_query_fragment_and_trailing_slash() {
    for url in [
        "https://northwind.atlassian.net/browse/PLAT-214?focusedCommentId=10001",
        "https://northwind.atlassian.net/browse/PLAT-214#comment-1",
        "https://northwind.atlassian.net/browse/PLAT-214/",
        "  https://northwind.atlassian.net/browse/PLAT-214  ",
    ] {
        assert_eq!(target::parse(url), Some(target()), "{url}");
    }
}

#[test]
fn parse_refuses_what_is_not_an_issue_of_a_cloud_site() {
    for url in [
        "http://northwind.atlassian.net/browse/PLAT-214",
        "https://atlassian.net/browse/PLAT-214",
        "https://a.b.atlassian.net/browse/PLAT-214",
        "https://northwind.atlassian.net.evil.test/browse/PLAT-214",
        "https://evil.test/northwind.atlassian.net/browse/PLAT-214",
        "https://user@northwind.atlassian.net/browse/PLAT-214",
        "https://northwind.atlassian.net:8443/browse/PLAT-214",
        "https://northwind.atlassian.net/browse/",
        "https://northwind.atlassian.net/browse/PLAT",
        "https://northwind.atlassian.net/browse/PLAT-",
        "https://northwind.atlassian.net/browse/1PLAT-2",
        "https://northwind.atlassian.net/browse/P-2",
        "https://northwind.atlassian.net/browse/PLAT-2/extra",
        "https://northwind.atlassian.net/jira/software/projects/PLAT/boards/1",
        "https://-northwind.atlassian.net/browse/PLAT-214",
        "",
    ] {
        assert_eq!(target::parse(url), None, "{url}");
    }
}

#[test]
fn site_is_normalised_to_a_host() {
    for typed in [
        "northwind.atlassian.net",
        "  Northwind.Atlassian.Net ",
        "https://northwind.atlassian.net",
        "https://northwind.atlassian.net/",
        "https://northwind.atlassian.net/jira/your-work?x=1",
        "northwind.atlassian.net.",
    ] {
        assert_eq!(
            target::normalise_site(typed).as_deref(),
            Some(SITE),
            "{typed}"
        );
    }
}

#[test]
fn site_must_be_a_cloud_site() {
    for typed in [
        "",
        "northwind",
        "atlassian.net",
        "northwind.atlassian.com",
        "northwind.atlassian.net.evil.test",
        "http://northwind.atlassian.net",
        "ftp://northwind.atlassian.net",
        "https://user@northwind.atlassian.net",
        "northwind.atlassian.net:8443",
        "a.b.atlassian.net",
        "north wind.atlassian.net",
    ] {
        assert_eq!(target::normalise_site(typed), None, "{typed}");
    }
}

#[test]
fn key_follows_the_jira_pattern() {
    assert_eq!(target::valid_key("PLAT-214").as_deref(), Some("PLAT-214"));
    assert_eq!(target::valid_key("A1_B-9").as_deref(), Some("A1_B-9"));
    for key in [
        "",
        "PLAT",
        "-1",
        "P-1",
        "PLAT-x",
        "PLAT-1-2x",
        "PLAT 1-2",
        "PL/AT-1",
    ] {
        assert_eq!(target::valid_key(key), None, "{key}");
    }
}

#[test]
fn ids_round_trip_and_are_checked_again() {
    let target = target();
    for (id, action) in [
        (ids::open_panel(&target), Action::OpenPanel(target.clone())),
        (ids::refresh(&target), Action::Refresh(target.clone())),
        (ids::open(&target), Action::Open(target.clone())),
        (ids::preview(&target), Action::Preview(target.clone())),
        (ids::retry(&target), Action::Retry(target.clone())),
        (ids::sign_in(SITE), Action::SignIn(SITE.into())),
        (ids::sign_in(""), Action::SignIn(String::new())),
    ] {
        assert_eq!(ids::parse(&id), Some(action), "{id}");
    }
    for id in [
        "open|evil.test|PLAT-1",
        "open|northwind.atlassian.net|nokey",
        "open|northwind.atlassian.net|PLAT-1|x",
        "sign-in|evil.test",
        "sign-in|northwind.atlassian.net|x",
        "launch|northwind.atlassian.net|PLAT-1",
        "open",
        "",
    ] {
        assert_eq!(ids::parse(id), None, "{id}");
    }
}

// Authorization and requests.

#[test]
fn base64_matches_the_standard_vectors() {
    for (plain, coded) in [
        ("", ""),
        ("f", "Zg=="),
        ("fo", "Zm8="),
        ("foo", "Zm9v"),
        ("foob", "Zm9vYg=="),
        ("fooba", "Zm9vYmE="),
        ("foobar", "Zm9vYmFy"),
    ] {
        assert_eq!(api::base64(plain.as_bytes()), coded);
    }
}

#[test]
fn auth_header_is_basic_with_email_and_token() {
    assert_eq!(api::auth_header("user", "pass"), "Basic dXNlcjpwYXNz");
    assert_eq!(api::auth_header(" user ", " pass "), "Basic dXNlcjpwYXNz");
}

#[test]
fn issue_request_goes_to_the_signed_in_site_with_basic_auth() {
    let fake = host();
    let calls = on_api(&fake, api_ok);
    render_in(&fake, URL);
    let calls = calls.borrow();
    assert_eq!(calls.len(), 1);
    let request = &calls[0];
    assert_eq!(request.method, Method::Get);
    assert_eq!(
        request.url,
        format!(
            "https://{SITE}/rest/api/3/issue/PLAT-214?fields={}",
            api::FIELDS
        )
    );
    for field in [
        "summary",
        "status",
        "assignee",
        "priority",
        "issuetype",
        "reporter",
        "created",
        "updated",
        "labels",
        "description",
        "comment",
    ] {
        assert!(request.url.contains(field), "{field}");
    }
    let auth = request
        .headers
        .iter()
        .find(|(name, _)| name == "authorization")
        .map(|(_, value)| value.clone())
        .unwrap();
    assert_eq!(auth, api::auth_header(EMAIL, TOKEN));
}

#[test]
fn a_link_for_another_site_sends_no_request_and_no_token() {
    let fake = host();
    let calls = on_api(&fake, api_ok);
    let card = render_in(&fake, URL_OTHER);
    assert!(calls.borrow().is_empty(), "no request for another site");
    assert_text(&card.tree, "Sign in to contoso.atlassian.net");
    assert!(buttons(&card.tree).contains(&ids::sign_in("contoso.atlassian.net")));
    let shown = texts(&card.tree).join("\n");
    assert!(!shown.contains(TOKEN));
    assert!(shown.contains(SITE), "the card names the site signed in to");
}

#[test]
fn issue_refuses_another_site_before_any_request() {
    let fake = host();
    let calls = on_api(&fake, api_ok);
    assert_eq!(
        api::issue("contoso.atlassian.net", "OPS-7").unwrap_err(),
        Failure::OtherSite(SITE.into())
    );
    assert!(calls.borrow().is_empty());
}

#[test]
fn creds_debug_hides_the_token() {
    let fake = host();
    let _ = &fake;
    let text = format!("{:?}", api::creds().unwrap());
    assert!(!text.contains(TOKEN));
}

// Cards.

#[test]
fn ok_card_shows_the_issue() {
    let fake = host();
    on_api(&fake, api_ok);
    let card = render_in(&fake, URL);
    assert_text(&card.tree, "PLAT-214");
    assert_text(&card.tree, "Sync stalls after the laptop wakes from sleep");
    assert_text(
        &card.tree,
        "Bug \u{b7} Priority High \u{b7} Assigned to Marta Vidal",
    );
    assert_text(&card.tree, "backend");
    assert_text(&card.tree, "2 comments");
    assert_eq!(
        badge_of(&card.tree),
        Some(("In Progress".into(), Tone::Info))
    );
    let ids = buttons(&card.tree);
    assert!(ids.contains(&ids::open_panel(&target())));
    assert!(ids.contains(&ids::open(&target())));
    assert_eq!(card.cache_seconds, cards::CACHE_LIVE);
}

#[test]
fn done_issue_has_a_success_badge_and_no_assignee() {
    let fake = host();
    on_api(&fake, api_ok);
    let card = render_in(&fake, URL_DONE);
    assert_eq!(badge_of(&card.tree), Some(("Done".into(), Tone::Success)));
    assert_text(&card.tree, "Task \u{b7} Unassigned");
    assert_text(&card.tree, "1 comment");
    assert_eq!(card.cache_seconds, cards::CACHE_SETTLED);
}

#[test]
fn status_categories_map_to_tones() {
    assert_eq!(cards::status_tone("new"), Tone::Muted);
    assert_eq!(cards::status_tone("indeterminate"), Tone::Info);
    assert_eq!(cards::status_tone("done"), Tone::Success);
    assert_eq!(cards::status_tone("something-new"), Tone::Muted);
}

#[test]
fn unsigned_card_offers_sign_in_and_makes_no_request() {
    let fake = host_signed_out();
    let calls = on_api(&fake, api_ok);
    let card = render_in(&fake, URL);
    assert!(calls.borrow().is_empty());
    assert_text(&card.tree, "Sign in to northwind.atlassian.net");
    assert!(buttons(&card.tree).contains(&ids::sign_in(SITE)));
    assert_eq!(card.cache_seconds, cards::CACHE_FAILURE);
}

#[test]
fn unauthorized_card_asks_to_sign_in_again() {
    let fake = host();
    on_api(&fake, |_| status(401));
    let card = render_in(&fake, URL);
    assert_text(&card.tree, "Jira rejected your sign-in");
    assert!(buttons(&card.tree).contains(&ids::sign_in(SITE)));
}

#[test]
fn forbidden_and_not_found_cards_explain_and_offer_the_browser() {
    let fake = host();
    on_api(&fake, |_| status(403));
    let card = render_in(&fake, URL);
    assert_text(&card.tree, "Your account is not allowed to see this issue.");
    assert!(buttons(&card.tree).contains(&ids::open(&target())));

    on_api(&fake, |_| status(404));
    let card = render_in(&fake, URL);
    assert_text(
        &card.tree,
        "This issue does not exist, or your account cannot see it.",
    );
    assert!(buttons(&card.tree).contains(&ids::open(&target())));
    assert_eq!(card.cache_seconds, cards::CACHE_FAILURE);
}

#[test]
fn offline_rate_limit_and_server_errors_offer_retry() {
    let fake = host();
    on_api(&fake, |_| Err(Error::Offline));
    let card = render_in(&fake, URL);
    assert_text(&card.tree, "Could not reach Jira. Check your connection.");
    assert!(buttons(&card.tree).contains(&ids::retry(&target())));

    on_api(&fake, |_| status(429));
    let card = render_in(&fake, URL);
    assert_text(
        &card.tree,
        "Jira is limiting requests. Try again in a moment.",
    );

    on_api(&fake, |_| status(502));
    let card = render_in(&fake, URL);
    assert_text(&card.tree, "Jira answered with status 502.");
    assert!(buttons(&card.tree).contains(&ids::retry(&target())));
}

#[test]
fn a_page_that_is_not_an_issue_cannot_be_previewed() {
    let fake = host();
    let calls = on_api(&fake, api_ok);
    let card = render_in(&fake, "https://northwind.atlassian.net/jira/your-work");
    assert_text(&card.tree, "This link cannot be previewed.");
    assert!(calls.borrow().is_empty());
}

#[test]
fn auto_expand_off_shows_a_collapsed_card_without_a_request() {
    let fake = host();
    fake.set_setting("auto_expand", SettingValue::Toggle(false));
    let calls = on_api(&fake, api_ok);
    let card = render_in(&fake, URL);
    assert!(calls.borrow().is_empty());
    assert!(buttons(&card.tree).contains(&ids::preview(&target())));

    click(&fake, VIEW, &ids::preview(&target())).unwrap();
    assert_eq!(calls.borrow().len(), 1);
    assert_text(&last_update(&fake), "PLAT-214");
}

#[test]
fn render_for_another_renderer_is_not_found() {
    let fake = host();
    let context = Context {
        workspace: None,
        conversation: None,
        thread: None,
        message: None,
    };
    let result = JiraPreviewer::render(VIEW.into(), "other".into(), URL.into(), context);
    assert!(matches!(result, Err(Error::NotFound)));
    let _ = fake;
}

// Clicks and the panel.

#[test]
fn open_in_browser_opens_the_issue_link() {
    let fake = host();
    click(&fake, VIEW, &ids::open(&target())).unwrap();
    assert!(fake.ui_calls().iter().any(|call| matches!(
        call,
        UiCall::OpenUrl { url } if url == URL
    )));
}

#[test]
fn open_panel_loads_and_draws_the_issue() {
    let fake = host();
    let calls = on_api(&fake, api_ok);
    click(&fake, VIEW, &ids::open_panel(&target())).unwrap();
    assert_eq!(calls.borrow().len(), 1);
    let opened = fake
        .ui_calls()
        .into_iter()
        .any(|call| matches!(call, UiCall::OpenPanel { panel, .. } if panel == "issue"));
    assert!(opened);
    let tree = last_update(&fake);
    assert_text(&tree, "Sync stalls after the laptop wakes from sleep");
    assert_text(&tree, "Reported by Joan Serra");
    assert_text(&tree, "Created 2026-11-20");
    assert_text(&tree, "Updated 2026-12-01");
    assert_text(
        &tree,
        "After waking the laptop the socket never reconnects.\nSeen on two machines.\n- Close the lid\n- Ask @Marta",
    );
    assert!(buttons(&tree).contains(&ids::refresh(&target())));
}

#[test]
fn panel_shows_the_latest_comments_with_author_time_and_text() {
    let fake = host();
    on_api(&fake, api_ok);
    click(&fake, VIEW, &ids::open_panel(&target())).unwrap();
    let tree = last_update(&fake);
    assert_text(&tree, "2 comments");
    assert_text(&tree, "Marta Vidal, 2026-11-21 10:05");
    assert_text(
        &tree,
        "Reproduced on my laptop.\nLooking at the socket code.",
    );
    assert_text(&tree, "Joan Serra, 2026-12-01 16:40");
    assert_text(&tree, "Fix is in review.");
}

#[test]
fn panel_draws_at_most_the_twenty_latest_comments() {
    let _fake = host();
    let many: Vec<serde_json::Value> = (0..30)
        .map(|n| {
            serde_json::json!({
                "author": { "displayName": "Someone" },
                "created": "2026-12-01T10:00:00.000+0100",
                "body": adf::doc(&format!("comment number {n}")),
            })
        })
        .collect();
    let mut issue: serde_json::Value = serde_json::from_str(ISSUE).unwrap();
    issue["fields"]["comment"] = serde_json::json!({ "total": 30, "comments": many });
    let tree = panel::issue(&issue, &target()).build();
    let all = texts(&tree);
    assert!(all.iter().any(|t| t == "comment number 29"));
    assert!(all.iter().any(|t| t == "comment number 10"));
    assert!(!all.iter().any(|t| t == "comment number 9"));
    assert!(all.iter().any(|t| t == "30 comments"));
}

#[test]
fn panel_text_stays_inside_the_host_view_limit_in_wide_scripts() {
    let _fake = host();
    // 4,000 characters of 4 bytes each, in the description and 20 comments.
    let wide = |tag: &str| format!("{tag}{}", "\u{1F600}".repeat(3_990));
    let many: Vec<serde_json::Value> = (0..20)
        .map(|n| {
            serde_json::json!({
                "author": { "displayName": "Someone" },
                "created": "2026-12-01T10:00:00.000+0100",
                "body": adf::doc(&wide(&format!("c{n:02} "))),
            })
        })
        .collect();
    let mut issue: serde_json::Value = serde_json::from_str(ISSUE).unwrap();
    issue["fields"]["description"] = adf::doc(&wide("desc "));
    issue["fields"]["comment"] = serde_json::json!({ "total": 20, "comments": many });
    let tree = panel::issue(&issue, &target()).build();
    assert!(view::validate(&tree).is_ok(), "{:?}", view::validate(&tree));
    let all = texts(&tree);
    // The newest stay, the oldest go, and the panel says so.
    assert!(all.iter().any(|t| t.starts_with("c19 ")));
    assert!(!all.iter().any(|t| t.starts_with("c00 ")));
    assert!(all.iter().any(|t| t.starts_with("desc ")));
    assert!(
        all.iter().any(|t| t.contains("earlier comments not shown")),
        "{all:?}"
    );
}

#[test]
fn the_too_large_panel_is_a_valid_note_with_the_way_to_the_browser() {
    let _fake = host();
    let tree = panel::too_large(&target()).build();
    assert!(view::validate(&tree).is_ok());
    assert!(buttons(&tree).contains(&ids::open(&target())));
}

#[test]
fn panel_without_a_description_says_so() {
    let fake = host();
    on_api(&fake, api_ok);
    click(
        &fake,
        VIEW,
        &ids::open_panel(&Target {
            site: SITE.into(),
            key: "PLAT-101".into(),
        }),
    )
    .unwrap();
    assert_text(&last_update(&fake), "No description.");
}

#[test]
fn panel_failure_draws_a_card_and_retry_loads_again() {
    let fake = host();
    on_api(&fake, |_| status(404));
    click(&fake, VIEW, &ids::open_panel(&target())).unwrap();
    let tree = last_update(&fake);
    assert_text(
        &tree,
        "This issue does not exist, or your account cannot see it.",
    );

    let calls = on_api(&fake, api_ok);
    let panel = VIEWS.with(|views| views.panel.clone()).expect("a panel");
    click(&fake, &panel.0, &ids::retry(&target())).unwrap();
    assert_eq!(calls.borrow().len(), 1);
    assert_text(&last_update(&fake), "Reported by Joan Serra");
}

#[test]
fn refresh_event_reloads_the_panel_and_does_nothing_for_a_card() {
    let fake = host();
    let calls = on_api(&fake, api_ok);
    click(&fake, VIEW, &ids::open_panel(&target())).unwrap();
    let panel = VIEWS.with(|views| views.panel.clone()).unwrap().0;
    calls.borrow_mut().clear();
    JiraPreviewer::view_event(panel, Event::Refresh).unwrap();
    assert_eq!(calls.borrow().len(), 1);
    JiraPreviewer::view_event("some-card".into(), Event::Refresh).unwrap();
    assert_eq!(calls.borrow().len(), 1);
}

#[test]
fn rich_text_is_flattened_to_plain_text() {
    let doc: serde_json::Value = serde_json::from_str(
        r#"{"type":"doc","content":[
            {"type":"heading","content":[{"type":"text","text":"Title"}]},
            {"type":"codeBlock","content":[{"type":"text","text":"let x = 1;"}]},
            {"type":"paragraph","content":[
                {"type":"emoji","attrs":{"shortName":":+1:"}},
                {"type":"inlineCard","attrs":{"url":"https://northwind.atlassian.net/browse/PLAT-1"}}]}]}"#,
    )
    .unwrap();
    assert_eq!(
        panel::plain(&doc),
        "Title\nlet x = 1;\n:+1:https://northwind.atlassian.net/browse/PLAT-1"
    );
    assert_eq!(panel::plain(&serde_json::json!("old text")), "old text");
    assert_eq!(panel::plain(&serde_json::Value::Null), "");
}

#[test]
fn rich_text_is_cut_and_deep_nesting_is_bounded() {
    let long = "x".repeat(panel::MAX_TEXT_CHARS * 2);
    let doc = serde_json::json!({"type":"doc","content":[
        {"type":"paragraph","content":[{"type":"text","text":long}]}]});
    assert_eq!(panel::plain(&doc).chars().count(), panel::MAX_TEXT_CHARS);

    let mut nested = serde_json::json!({"type":"text","text":"deep"});
    for _ in 0..200 {
        nested = serde_json::json!({"type":"blockquote","content":[nested]});
    }
    assert_eq!(panel::plain(&nested), "");
}

// Sign-in from Settings.

fn press(
    fake: &FakeHost,
    view: &str,
    form: &str,
    fields: Vec<(&str, &str)>,
    button: &str,
) -> Result<(), Error> {
    fake.set_invocation(Invocation::UserAction);
    let mut values: Vec<(String, FieldValue)> = fields
        .into_iter()
        .map(|(id, value)| (id.to_owned(), FieldValue::Text(value.to_owned())))
        .collect();
    values.push((button.to_owned(), FieldValue::Toggle(true)));
    JiraPreviewer::view_event(
        view.into(),
        Event::Submit(SubmitEvent {
            form: form.into(),
            values,
        }),
    )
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

fn posts(calls: &Calls) -> Vec<Request> {
    calls
        .borrow()
        .iter()
        .filter(|r| r.method == Method::Post)
        .cloned()
        .collect()
}

fn body_json(request: &Request) -> serde_json::Value {
    serde_json::from_slice(request.body.as_deref().unwrap_or_default()).unwrap()
}

/// Jira for reads and writes of the fixtures.
fn api_writes(request: &Request) -> Result<Response, Error> {
    let path = request
        .url
        .strip_prefix("https://northwind.atlassian.net")
        .expect("a request to the signed-in site only");
    match (&request.method, path) {
        (Method::Get, "/rest/api/3/issue/PLAT-214/transitions") => ok(TRANSITIONS),
        (Method::Post, "/rest/api/3/issue/PLAT-214/transitions") => status(204),
        (Method::Post, "/rest/api/3/issue/PLAT-214/comment") => status(201),
        (Method::Get, p) if p.starts_with("/rest/api/3/project/search") => ok(PROJECTS),
        (Method::Get, p) if p.starts_with("/rest/api/3/issue/createmeta/PLAT/issuetypes") => {
            ok(ISSUE_TYPES)
        }
        (Method::Get, p) if p.starts_with("/rest/api/3/issue/createmeta/OPS/issuetypes") => {
            ok(ISSUE_TYPES)
        }
        (Method::Post, "/rest/api/3/issue") => Ok(Response {
            status: 201,
            headers: Vec::new(),
            body: CREATED.as_bytes().to_vec(),
        }),
        (Method::Get, _) => api_ok(request),
        _ => status(404),
    }
}

fn refusal(message: &str) -> Result<Response, Error> {
    Ok(Response {
        status: 400,
        headers: Vec::new(),
        body: format!("{{\"errorMessages\":[\"{message}\"],\"errors\":{{}}}}").into_bytes(),
    })
}

#[test]
fn the_login_panel_explains_the_steps_and_has_no_inputs() {
    let fake = host_signed_out();
    click(&fake, VIEW, &ids::sign_in("contoso.atlassian.net")).unwrap();
    assert!(
        fake.ui_calls()
            .iter()
            .any(|call| matches!(call, UiCall::OpenPanel { panel, .. } if panel == "login"))
    );
    let tree = last_update(&fake);
    assert!(
        !tree
            .nodes
            .iter()
            .any(|node| matches!(node.kind, NodeKind::Input(_))),
        "the token is typed in Settings, never here"
    );
    let ids_seen = buttons(&tree);
    assert!(ids_seen.contains(&ids::LOGIN_TOKEN_PAGE.to_owned()));
    assert!(ids_seen.contains(&ids::LOGIN_CHECK.to_owned()));
    assert!(texts(&tree).iter().any(|t| t.contains("Settings")));
}

#[test]
fn create_token_button_opens_the_atlassian_token_page() {
    let fake = host_signed_out();
    click(&fake, VIEW, ids::LOGIN_TOKEN_PAGE).unwrap();
    assert!(fake.ui_calls().iter().any(|call| matches!(
        call,
        UiCall::OpenUrl { url } if url == strings::API_TOKEN_URL
    )));
}

#[test]
fn check_sign_in_verifies_the_saved_settings_and_shows_the_account() {
    let fake = host();
    let calls = on_api(&fake, api_ok);
    click(&fake, VIEW, &ids::sign_in("")).unwrap();
    let login = VIEWS.with(|views| views.login.clone()).unwrap().0;
    assert!(calls.borrow().is_empty(), "opening the panel asks nothing");
    click(&fake, &login, ids::LOGIN_CHECK).unwrap();

    let calls = calls.borrow();
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0].url, format!("https://{SITE}/rest/api/3/myself"));
    assert!(
        calls[0].headers.iter().any(
            |(name, value)| name == "authorization" && *value == api::auth_header(EMAIL, TOKEN)
        )
    );
    let tree = last_update(&fake);
    assert!(texts(&tree).iter().any(|t| t.contains("Ana Roca")));
    assert!(!texts(&tree).iter().any(|t| t.contains(TOKEN)));
}

#[test]
fn check_sign_in_without_settings_makes_no_request() {
    let fake = host_signed_out();
    let calls = on_api(&fake, api_ok);
    click(&fake, VIEW, &ids::sign_in("")).unwrap();
    let login = VIEWS.with(|views| views.login.clone()).unwrap().0;
    click(&fake, &login, ids::LOGIN_CHECK).unwrap();
    assert!(calls.borrow().is_empty());
}

#[test]
fn a_rejected_token_or_a_foreign_site_is_reported_and_sends_nothing_foreign() {
    let fake = host();
    on_api(&fake, |_| status(401));
    click(&fake, VIEW, &ids::sign_in("")).unwrap();
    let login = VIEWS.with(|views| views.login.clone()).unwrap().0;
    click(&fake, &login, ids::LOGIN_CHECK).unwrap();
    assert!(texts(&last_update(&fake)).iter().any(|t| t.contains(SITE)));

    let fake = host_signed_out();
    sign_in_settings(&fake, "evil.test", EMAIL, TOKEN);
    let calls = on_api(&fake, api_ok);
    assert_eq!(api::verify_saved().unwrap_err(), Failure::BadSite);
    assert!(calls.borrow().is_empty(), "the token never left the plugin");
}

#[test]
fn verify_only_talks_to_a_cloud_site() {
    let fake = host_signed_out();
    let calls = on_api(&fake, api_ok);
    assert_eq!(
        api::verify("evil.test", EMAIL, TOKEN),
        Err(Failure::BadSite)
    );
    assert!(calls.borrow().is_empty());
    let account = api::verify(SITE, EMAIL, TOKEN).unwrap();
    assert_eq!(account.name, "Ana Roca");
}

// Writes in the issue panel.

fn open_issue_panel(fake: &FakeHost) -> String {
    click(fake, VIEW, &ids::open_panel(&target())).unwrap();
    fake.ui_calls()
        .into_iter()
        .find_map(|call| match call {
            UiCall::OpenPanel { panel, view, .. } if panel == "issue" => Some(view),
            _ => None,
        })
        .expect("the issue panel opened")
}

#[test]
fn rich_text_in_a_comment_body_is_adf_paragraphs() {
    let body = adf::doc("first\nsecond\n\nthird");
    assert_eq!(body["type"], "doc");
    assert_eq!(body["version"], 1);
    let paragraphs = body["content"].as_array().unwrap();
    assert_eq!(paragraphs.len(), 2);
    assert_eq!(paragraphs[0]["type"], "paragraph");
    assert_eq!(paragraphs[0]["content"][1]["type"], "hardBreak");
    assert_eq!(paragraphs[1]["content"][0]["text"], "third");
}

#[test]
fn a_comment_needs_the_confirmation_before_any_post() {
    let fake = host();
    let calls = on_api(&fake, api_writes);
    let view = open_issue_panel(&fake);
    let form = ids::comment_form(&target());
    press(
        &fake,
        &view,
        &form,
        vec![(ids::COMMENT_BODY, "Looks fixed")],
        ids::COMMENT_POST,
    )
    .unwrap();
    assert!(posts(&calls).is_empty(), "nothing is sent before Post");
    let confirm = last_patch(&fake, ids::COMMENT_SLOT);
    assert!(buttons(&confirm).contains(&ids::COMMENT_CONFIRM.to_owned()));
    // The text is read-only here: no field to edit.
    assert!(texts(&confirm).iter().any(|t| t == "Looks fixed"));
    assert!(
        !confirm
            .nodes
            .iter()
            .any(|node| matches!(&node.kind, NodeKind::Textarea(_) | NodeKind::Input(_)))
    );

    // Keep editing sends nothing and draws the form with the text.
    let confirm_form = ids::comment_confirm_form(&target());
    press(&fake, &view, &confirm_form, vec![], ids::COMMENT_BACK).unwrap();
    assert!(posts(&calls).is_empty());
    let back = last_patch(&fake, ids::COMMENT_SLOT);
    assert!(back.nodes.iter().any(|node| matches!(
        &node.kind,
        NodeKind::Textarea(input) if input.value == "Looks fixed"
    )));

    // Post again, then confirm with a submit that carries other text:
    // what was confirmed is what is sent.
    press(
        &fake,
        &view,
        &ids::comment_form(&target()),
        vec![(ids::COMMENT_BODY, "Looks fixed")],
        ids::COMMENT_POST,
    )
    .unwrap();
    press(
        &fake,
        &view,
        &confirm_form,
        vec![(ids::COMMENT_BODY, "Something else entirely")],
        ids::COMMENT_CONFIRM,
    )
    .unwrap();
    let sent = posts(&calls);
    assert_eq!(sent.len(), 1);
    assert_eq!(
        sent[0].url,
        "https://northwind.atlassian.net/rest/api/3/issue/PLAT-214/comment"
    );
    assert_eq!(
        body_json(&sent[0])["body"]["content"][0]["content"][0]["text"],
        "Looks fixed"
    );
    assert_eq!(fake.toasts().len(), 1);
    assert_eq!(
        fake.toasts()[0].1,
        parla_client_plugin_sdk::host::ui::ToastKind::Success
    );
}

#[test]
fn an_empty_comment_is_not_confirmed_or_sent() {
    let fake = host();
    let calls = on_api(&fake, api_writes);
    let view = open_issue_panel(&fake);
    press(
        &fake,
        &view,
        &ids::comment_form(&target()),
        vec![(ids::COMMENT_BODY, "   ")],
        ids::COMMENT_POST,
    )
    .unwrap();
    assert!(posts(&calls).is_empty());
    assert!(
        !buttons(&last_patch(&fake, ids::COMMENT_SLOT)).contains(&ids::COMMENT_CONFIRM.to_owned())
    );
}

#[test]
fn a_confirm_without_the_frozen_comment_posts_nothing() {
    let fake = host();
    let calls = on_api(&fake, api_writes);
    let view = open_issue_panel(&fake);
    // No step before it (the instance was dropped, or the submit is forged).
    press(
        &fake,
        &view,
        &ids::comment_confirm_form(&target()),
        vec![(ids::COMMENT_BODY, "Forged")],
        ids::COMMENT_CONFIRM,
    )
    .unwrap();
    assert!(posts(&calls).is_empty());
    // A frozen text is used once.
    press(
        &fake,
        &view,
        &ids::comment_form(&target()),
        vec![(ids::COMMENT_BODY, "Once")],
        ids::COMMENT_POST,
    )
    .unwrap();
    let confirm = ids::comment_confirm_form(&target());
    press(&fake, &view, &confirm, vec![], ids::COMMENT_CONFIRM).unwrap();
    press(&fake, &view, &confirm, vec![], ids::COMMENT_CONFIRM).unwrap();
    assert_eq!(posts(&calls).len(), 1);
}

#[test]
fn an_empty_comment_is_refused_at_the_api_too() {
    let fake = host();
    let calls = on_api(&fake, api_writes);
    assert!(api::add_comment(SITE, "PLAT-214", " \n ").is_err());
    assert!(calls.borrow().is_empty());
}

#[test]
fn a_refused_comment_shows_jiras_message_and_keeps_the_text() {
    let fake = host();
    on_api(&fake, |request| {
        if request.method == Method::Post {
            return refusal("Comment body is too long.");
        }
        api_writes(request)
    });
    let view = open_issue_panel(&fake);
    press(
        &fake,
        &view,
        &ids::comment_form(&target()),
        vec![(ids::COMMENT_BODY, "My long text")],
        ids::COMMENT_POST,
    )
    .unwrap();
    press(
        &fake,
        &view,
        &ids::comment_confirm_form(&target()),
        vec![],
        ids::COMMENT_CONFIRM,
    )
    .unwrap();
    let tree = last_patch(&fake, ids::COMMENT_SLOT);
    assert!(
        texts(&tree)
            .iter()
            .any(|t| t.contains("Comment body is too long."))
    );
    let kept = tree.nodes.iter().any(|node| match &node.kind {
        NodeKind::Input(input) | NodeKind::Textarea(input) => input.value == "My long text",
        _ => false,
    });
    assert!(kept, "the typed text stays");
    assert!(fake.toasts().is_empty());
}

#[test]
fn moves_are_read_only_when_the_control_opens_then_posted_after_confirming() {
    let fake = host();
    let calls = on_api(&fake, api_writes);
    let view = open_issue_panel(&fake);
    assert!(
        !calls
            .borrow()
            .iter()
            .any(|r| r.url.ends_with("/transitions")),
        "the list is not read with the issue"
    );
    click(&fake, &view, &ids::moves(&target())).unwrap();
    assert!(
        calls
            .borrow()
            .iter()
            .any(|r| r.method == Method::Get && r.url.ends_with("/PLAT-214/transitions"))
    );
    let form = last_patch(&fake, ids::MOVE_SLOT);
    assert!(buttons(&form).contains(&ids::MOVE_GO.to_owned()));

    press(
        &fake,
        &view,
        &ids::move_form(&target()),
        vec![(ids::MOVE_CHOICE, "31|Done")],
        ids::MOVE_GO,
    )
    .unwrap();
    assert!(
        posts(&calls).is_empty(),
        "nothing is sent before the confirmation"
    );

    // The confirmation shows the move as text, not a picker.
    let confirm = last_patch(&fake, ids::MOVE_SLOT);
    assert!(texts(&confirm).iter().any(|t| t == "Done"));
    assert!(
        !confirm
            .nodes
            .iter()
            .any(|node| matches!(&node.kind, NodeKind::Select(_)))
    );

    // A submit that carries another move: the confirmed one is sent.
    press(
        &fake,
        &view,
        &ids::move_confirm_form(&target()),
        vec![(ids::MOVE_CHOICE, "11|Start work")],
        ids::MOVE_CONFIRM,
    )
    .unwrap();
    let sent = posts(&calls);
    assert_eq!(sent.len(), 1);
    assert_eq!(
        body_json(&sent[0]),
        serde_json::json!({"transition": {"id": "31"}})
    );
    assert_eq!(fake.toasts().len(), 1);
}

#[test]
fn a_move_with_a_forged_id_is_not_sent() {
    let fake = host();
    let calls = on_api(&fake, api_writes);
    let view = open_issue_panel(&fake);
    press(
        &fake,
        &view,
        &ids::move_confirm_form(&target()),
        vec![(ids::MOVE_CHOICE, "../x|Done")],
        ids::MOVE_CONFIRM,
    )
    .unwrap();
    assert!(posts(&calls).is_empty());
}

#[test]
fn transitions_skip_entries_with_a_bad_id() {
    let fake = host();
    on_api(&fake, api_writes);
    let list = api::transitions(SITE, "PLAT-214").unwrap();
    let names: Vec<&str> = list.iter().map(|t| t.name.as_str()).collect();
    assert_eq!(names, ["Start work", "Done"]);
}

#[test]
fn a_write_to_another_site_is_refused_before_any_request() {
    let fake = host();
    let calls = on_api(&fake, api_writes);
    assert!(api::add_comment("contoso.atlassian.net", "OPS-7", "x").is_err());
    assert!(api::transition("contoso.atlassian.net", "OPS-7", "1").is_err());
    assert!(calls.borrow().is_empty());
}

// Creating an issue.

fn open_create(fake: &FakeHost, summary: &str) -> String {
    fake.set_invocation(Invocation::UserAction);
    let context = Context {
        workspace: None,
        conversation: None,
        thread: None,
        message: None,
    };
    JiraPreviewer::run_slash(VIEW.into(), "/jira".into(), summary.into(), context).unwrap();
    VIEWS.with(|views| views.create.clone()).unwrap().0
}

fn input_value(tree: &ViewTree, id: &str) -> Option<String> {
    tree.nodes.iter().find_map(|node| match &node.kind {
        NodeKind::Input(input) if node.id.as_deref() == Some(id) => Some(input.value.clone()),
        _ => None,
    })
}

#[test]
fn slash_opens_the_create_panel_with_the_summary_and_reads_projects() {
    let fake = host();
    let calls = on_api(&fake, api_writes);
    open_create(&fake, "Fix the wake-up sync\nsecond line");
    assert!(
        fake.ui_calls()
            .iter()
            .any(|call| matches!(call, UiCall::OpenPanel { panel, .. } if panel == "create"))
    );
    let tree = last_update(&fake);
    assert_eq!(
        input_value(&tree, ids::CREATE_SUMMARY).as_deref(),
        Some("Fix the wake-up sync")
    );
    let calls = calls.borrow();
    assert!(
        calls
            .iter()
            .any(|r| r.url.contains("/rest/api/3/project/search?maxResults=50"))
    );
    assert!(posts_in(&calls).is_empty());
}

fn posts_in(calls: &[Request]) -> Vec<&Request> {
    calls.iter().filter(|r| r.method == Method::Post).collect()
}

#[test]
fn the_message_action_prefills_summary_description_and_project() {
    let draft = create::Draft::from_message(
        "Sync stalls on wake\nSeen twice",
        "https://chat.example/m/1",
        &["https://northwind.atlassian.net/browse/PLAT-214"],
    );
    assert_eq!(draft.summary, "Sync stalls on wake");
    assert_eq!(
        draft.description,
        "Sync stalls on wake\nSeen twice\n\nhttps://chat.example/m/1"
    );
    assert_eq!(draft.project().as_deref(), Some("PLAT"));

    let fake = host();
    on_api(&fake, api_writes);
    fake.set_invocation(Invocation::UserAction);
    let message_values = vec![
        (
            ids::MESSAGE_TEXT.to_owned(),
            FieldValue::Text("Sync stalls on wake\nSeen twice".into()),
        ),
        (
            ids::MESSAGE_LINK.to_owned(),
            FieldValue::Text("https://chat.example/m/1".into()),
        ),
        (
            ids::MESSAGE_URL.to_owned(),
            FieldValue::Text("https://northwind.atlassian.net/browse/PLAT-214".into()),
        ),
    ];
    JiraPreviewer::view_event(
        VIEW.into(),
        Event::Submit(SubmitEvent {
            form: ids::MESSAGE_FORM.into(),
            values: message_values,
        }),
    )
    .unwrap();
    let tree = last_update(&fake);
    assert_eq!(
        input_value(&tree, ids::CREATE_SUMMARY).as_deref(),
        Some("Sync stalls on wake")
    );
}

#[test]
fn create_asks_for_confirmation_then_posts_and_links_the_new_issue() {
    let fake = host();
    let calls = on_api(&fake, api_writes);
    let view = open_create(&fake, "New thing");
    let fields = vec![
        (ids::CREATE_PROJECT_TYPED, "PLAT"),
        (ids::CREATE_TYPE, "10001"),
        (ids::CREATE_SUMMARY, "New thing"),
        (ids::CREATE_DESCRIPTION, "Details"),
    ];
    press(
        &fake,
        &view,
        ids::CREATE_FORM,
        fields.clone(),
        ids::CREATE_SUBMIT,
    )
    .unwrap();
    assert!(posts(&calls).is_empty(), "the confirmation comes first");
    let tree = last_update(&fake);
    assert!(buttons(&tree).contains(&ids::CREATE_CONFIRM.to_owned()));
    // The values are read-only text on the confirmation step.
    assert!(
        !tree
            .nodes
            .iter()
            .any(|node| matches!(&node.kind, NodeKind::Input(_) | NodeKind::Textarea(_)))
    );
    assert!(texts(&tree).iter().any(|t| t == "New thing"));
    assert!(texts(&tree).iter().any(|t| t == "Details"));

    // Editing at the confirmation cannot change what is created.
    press(
        &fake,
        &view,
        ids::CREATE_CONFIRM_FORM,
        vec![
            (ids::CREATE_PROJECT_TYPED, "OPS"),
            (ids::CREATE_TYPE, "10002"),
            (ids::CREATE_SUMMARY, "Swapped"),
            (ids::CREATE_DESCRIPTION, "Swapped too"),
        ],
        ids::CREATE_CONFIRM,
    )
    .unwrap();
    let sent = posts(&calls);
    assert_eq!(sent.len(), 1);
    let body = body_json(&sent[0]);
    assert_eq!(body["fields"]["project"]["key"], "PLAT");
    assert_eq!(body["fields"]["issuetype"]["id"], "10001");
    assert_eq!(body["fields"]["summary"], "New thing");
    assert_eq!(body["fields"]["description"]["type"], "doc");
    let tree = last_update(&fake);
    assert!(texts(&tree).iter().any(|t| t.contains("PLAT-300")));
    assert_eq!(fake.toasts().len(), 1);
}

#[test]
fn create_keep_editing_returns_to_the_form_with_the_values_and_a_lost_step_creates_nothing() {
    let fake = host();
    let calls = on_api(&fake, api_writes);
    let view = open_create(&fake, "New thing");
    // A confirm with no step before it creates nothing.
    press(
        &fake,
        &view,
        ids::CREATE_CONFIRM_FORM,
        vec![
            (ids::CREATE_PROJECT_TYPED, "PLAT"),
            (ids::CREATE_SUMMARY, "Forged"),
        ],
        ids::CREATE_CONFIRM,
    )
    .unwrap();
    assert!(posts(&calls).is_empty());

    press(
        &fake,
        &view,
        ids::CREATE_FORM,
        vec![
            (ids::CREATE_PROJECT_TYPED, "PLAT"),
            (ids::CREATE_TYPE, "10001"),
            (ids::CREATE_SUMMARY, "Kept"),
            (ids::CREATE_DESCRIPTION, "Body"),
        ],
        ids::CREATE_SUBMIT,
    )
    .unwrap();
    press(
        &fake,
        &view,
        ids::CREATE_CONFIRM_FORM,
        vec![],
        ids::CREATE_BACK,
    )
    .unwrap();
    assert!(posts(&calls).is_empty());
    let tree = last_update(&fake);
    assert_eq!(
        input_value(&tree, ids::CREATE_SUMMARY).as_deref(),
        Some("Kept")
    );
    // The frozen values were used up: a second confirm creates nothing.
    press(
        &fake,
        &view,
        ids::CREATE_CONFIRM_FORM,
        vec![],
        ids::CREATE_CONFIRM,
    )
    .unwrap();
    assert!(posts(&calls).is_empty());
}

#[test]
fn create_refused_by_jira_keeps_the_form_and_shows_the_first_message() {
    let fake = host();
    on_api(&fake, |request| {
        if request.method == Method::Post {
            return refusal("Summary is required by this project.");
        }
        api_writes(request)
    });
    let view = open_create(&fake, "x");
    let fields = vec![
        (ids::CREATE_PROJECT_TYPED, "PLAT"),
        (ids::CREATE_TYPE, "10001"),
        (ids::CREATE_SUMMARY, "Kept summary"),
        (ids::CREATE_DESCRIPTION, ""),
    ];
    press(&fake, &view, ids::CREATE_FORM, fields, ids::CREATE_SUBMIT).unwrap();
    press(
        &fake,
        &view,
        ids::CREATE_CONFIRM_FORM,
        vec![],
        ids::CREATE_CONFIRM,
    )
    .unwrap();
    let tree = last_update(&fake);
    assert!(
        texts(&tree)
            .iter()
            .any(|t| t.contains("Summary is required by this project."))
    );
    assert_eq!(
        input_value(&tree, ids::CREATE_SUMMARY).as_deref(),
        Some("Kept summary")
    );
    assert!(fake.toasts().is_empty());
}

#[test]
fn create_without_a_project_or_summary_sends_nothing() {
    let fake = host();
    let calls = on_api(&fake, api_writes);
    let view = open_create(&fake, "");
    press(
        &fake,
        &view,
        ids::CREATE_FORM,
        vec![(ids::CREATE_SUMMARY, "Only a summary")],
        ids::CREATE_SUBMIT,
    )
    .unwrap();
    press(
        &fake,
        &view,
        ids::CREATE_FORM,
        vec![
            (ids::CREATE_PROJECT_TYPED, "PLAT"),
            (ids::CREATE_SUMMARY, "  "),
        ],
        ids::CREATE_SUBMIT,
    )
    .unwrap();
    assert!(posts(&calls).is_empty());
}

#[test]
fn create_without_a_sign_in_asks_to_sign_in_and_sends_nothing() {
    let fake = host_signed_out();
    let calls = on_api(&fake, api_writes);
    open_create(&fake, "x");
    assert!(calls.borrow().is_empty());
}

#[test]
fn issue_types_skip_subtasks_and_projects_skip_bad_keys() {
    let fake = host();
    on_api(&fake, api_writes);
    let projects = api::projects(SITE).unwrap();
    let keys: Vec<&str> = projects.iter().map(|p| p.key.as_str()).collect();
    assert_eq!(keys, ["PLAT", "OPS"]);
    let types = api::issue_types(SITE, "PLAT").unwrap();
    let names: Vec<&str> = types.iter().map(|t| t.name.as_str()).collect();
    assert_eq!(names, ["Task", "Bug"]);
    assert!(api::issue_types(SITE, "../x").is_err());
}

// The cache.

#[test]
fn an_etag_is_kept_and_a_304_serves_the_stored_body() {
    let fake = host();
    let seen = Rc::new(RefCell::new(Vec::<Option<String>>::new()));
    let log = seen.clone();
    fake.on_http(move |request| {
        let etag = request
            .headers
            .iter()
            .find(|(name, _)| name == "if-none-match")
            .map(|(_, value)| value.clone());
        log.borrow_mut().push(etag.clone());
        if etag.is_some() {
            return status(304);
        }
        Ok(Response {
            status: 200,
            headers: vec![("ETag".into(), "\"v1\"".into())],
            body: ISSUE.as_bytes().to_vec(),
        })
    });
    let first = render_in(&fake, URL);
    let second = render_in(&fake, URL);
    assert_eq!(*seen.borrow(), vec![None, Some("\"v1\"".to_owned())]);
    assert_eq!(first.tree, second.tree);
    assert_text(&second.tree, "PLAT-214");
}

#[test]
fn changing_the_site_email_or_token_empties_the_cache() {
    for change in 0..3 {
        let fake = host();
        on_api(&fake, api_ok);
        render_in(&fake, URL);
        api::cache_put("https://northwind.atlassian.net/x", "\"e\"", vec![0; 10]);
        assert_eq!(api::cache_size().0, 1);
        match change {
            0 => secrets::secret_set("api_token", "another-token").unwrap(),
            1 => fake.set_setting("email", SettingValue::Text("joan@northwind.test".into())),
            _ => fake.set_setting("site", SettingValue::Text("northwind.atlassian.net".into())),
        }
        render_in(&fake, URL);
        let expected = usize::from(change == 2);
        assert_eq!(api::cache_size().0, expected, "change {change}");
    }
}

#[test]
fn another_token_does_not_reuse_stored_answers() {
    let fake = host();
    let seen = Rc::new(RefCell::new(Vec::<bool>::new()));
    let log = seen.clone();
    fake.on_http(move |request| {
        log.borrow_mut().push(
            request
                .headers
                .iter()
                .any(|(name, _)| name == "if-none-match"),
        );
        Ok(Response {
            status: 200,
            headers: vec![("etag".into(), "\"v1\"".into())],
            body: ISSUE.as_bytes().to_vec(),
        })
    });
    render_in(&fake, URL);
    // The token changes behind the plugin's back (another instance saved).
    secrets::secret_set("api_token", "swapped").unwrap();
    render_in(&fake, URL);
    assert_eq!(*seen.borrow(), vec![false, false]);
}

#[test]
fn the_cache_is_bounded_by_entries_and_bytes() {
    let fake = host();
    for i in 0..(api::CACHE_ENTRIES * 3) {
        api::cache_put(
            &format!("https://northwind.atlassian.net/{i}"),
            "\"e\"",
            vec![0; 8],
        );
    }
    assert_eq!(api::cache_size().0, api::CACHE_ENTRIES);

    api::clear_cache();
    let body = api::CACHE_BODY_MAX;
    for i in 0..20 {
        api::cache_put(
            &format!("https://northwind.atlassian.net/big{i}"),
            "\"e\"",
            vec![0; body],
        );
    }
    let (entries, bytes) = api::cache_size();
    assert!(bytes <= api::CACHE_BYTES, "{bytes}");
    assert!(entries <= api::CACHE_BYTES / body);

    api::cache_put(
        "https://northwind.atlassian.net/huge",
        "\"e\"",
        vec![0; body + 1],
    );
    assert!(api::cache_size().1 <= api::CACHE_BYTES);
    api::clear_cache();
    assert_eq!(api::cache_size(), (0, 0));
    let _ = fake;
}

#[test]
fn putting_a_key_again_replaces_it() {
    let fake = host();
    api::cache_put("https://northwind.atlassian.net/a", "\"1\"", vec![0; 100]);
    api::cache_put("https://northwind.atlassian.net/a", "\"2\"", vec![0; 40]);
    assert_eq!(api::cache_size(), (1, 40));
    let _ = fake;
}

// Manifest and strings.

fn manifest() -> toml::Table {
    MANIFEST.parse().expect("plugin.toml is not valid TOML")
}

#[test]
fn manifest_grants_only_the_jira_cloud_hosts() {
    let manifest = manifest();
    assert_eq!(manifest["id"].as_str(), Some("jira"));
    assert_eq!(manifest["name"].as_str(), Some("Jira"));
    assert_eq!(manifest["api"].as_str(), Some("0.2"));
    let caps = manifest["capabilities"].as_table().unwrap();
    assert!(caps.get("exec").is_none(), "the plugin runs no program");
    let hosts: Vec<&str> = caps["network"]
        .as_array()
        .unwrap()
        .iter()
        .map(|host| host.as_str().unwrap())
        .collect();
    assert_eq!(hosts, ["*.atlassian.net", "id.atlassian.com"]);
    assert_eq!(caps["panel"].as_bool(), Some(true));
    assert!(caps.get("storage").is_none(), "settings hold the sign-in");
    assert!(
        caps.get("workspace_read").is_none(),
        "the host hands the message over; no workspace read"
    );
    let renderer = &manifest["renderers"].as_array().unwrap()[0];
    assert_eq!(renderer["id"].as_str(), Some(RENDERER));
    let patterns: Vec<&str> = renderer["patterns"]
        .as_array()
        .unwrap()
        .iter()
        .map(|p| p.as_str().unwrap())
        .collect();
    assert_eq!(patterns, ["*.atlassian.net/browse/*"]);
    let panels: Vec<&str> = manifest["panels"]
        .as_array()
        .unwrap()
        .iter()
        .map(|p| p["id"].as_str().unwrap())
        .collect();
    assert!(panels.contains(&PANEL) && panels.contains(&LOGIN_PANEL));
    let settings = manifest["settings"].as_array().unwrap();
    let key = |name: &str| {
        settings
            .iter()
            .find(|s| s["key"].as_str() == Some(name))
            .unwrap_or_else(|| panic!("setting {name}"))
    };
    assert_eq!(key("auto_expand")["default"].as_bool(), Some(true));
    assert_eq!(key("site")["type"].as_str(), Some("string"));
    assert_eq!(key("email")["type"].as_str(), Some("string"));
    assert_eq!(key("api_token")["type"].as_str(), Some("secret"));
    let actions = manifest["message_actions"].as_array().unwrap();
    assert_eq!(actions[0]["id"].as_str(), Some("create_issue"));
    let slash = manifest["slash"].as_array().unwrap();
    assert_eq!(slash[0]["name"].as_str(), Some("/jira"));
    let panels: Vec<&str> = manifest["panels"]
        .as_array()
        .unwrap()
        .iter()
        .map(|p| p["id"].as_str().unwrap())
        .collect();
    assert!(panels.contains(&"create"));
}

fn keys_of(ftl: &str) -> Vec<String> {
    let mut keys: Vec<String> = ftl
        .lines()
        .filter(|line| !line.starts_with('#'))
        .filter_map(|line| line.split_once(" = "))
        .map(|(key, _)| key.to_owned())
        .collect();
    keys.sort();
    keys
}

#[test]
fn every_locale_has_the_same_keys_and_real_translations() {
    let en = include_str!("../i18n/en.ftl");
    let es = include_str!("../i18n/es.ftl");
    let ca = include_str!("../i18n/ca.ftl");
    assert_eq!(keys_of(en), keys_of(es));
    assert_eq!(keys_of(en), keys_of(ca));
    for (name, text) in [("es", es), ("ca", ca)] {
        let same = en
            .lines()
            .filter(|line| !line.starts_with('#'))
            .filter(|line| line.contains(" = ") && text.lines().any(|other| other == *line))
            .count();
        assert!(same <= 4, "{name} repeats {same} English lines");
    }
}

#[test]
fn every_key_the_code_asks_for_is_in_the_catalog() {
    let en = include_str!("../i18n/en.ftl");
    let known = keys_of(en);
    for file in [
        include_str!("cards.rs"),
        include_str!("login.rs"),
        include_str!("panel.rs"),
        include_str!("lib.rs"),
    ] {
        for call in ["strings::t(\"", "strings::ta(\""] {
            for piece in file.split(call).skip(1) {
                let key = piece.split('"').next().unwrap();
                assert!(known.iter().any(|k| k == key), "missing key `{key}`");
            }
        }
    }
}

#[test]
fn comments_pick_the_plural_form() {
    let fake = host_signed_out();
    assert_eq!(strings::comments(1), "1 comment");
    assert_eq!(strings::comments(3), "3 comments");
    let _ = fake;
}
