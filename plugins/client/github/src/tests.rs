use std::cell::RefCell;
use std::rc::Rc;

use parla_client_plugin_sdk::Error;
use parla_client_plugin_sdk::host::http::{Method, Request, Response};
use parla_client_plugin_sdk::host::settings::SettingValue;
use parla_client_plugin_sdk::host::ui::ToastKind;
use parla_client_plugin_sdk::renderer::Rendered;
use parla_client_plugin_sdk::testing::{FakeHost, Invocation, UiCall};
use parla_client_plugin_sdk::types::Context;
use parla_client_plugin_sdk::view::{
    self, Event, FieldValue, IndexEvent, NodeKind, SubmitEvent, Tone, ViewTree,
};

use super::*;
use crate::api::{Failure, Review};
use crate::target::{Repo, Target};

const MANIFEST: &str = include_str!("../plugin.toml");
const PR: &str = include_str!("../tests/fixtures/pr-rest.json");
const PR_MERGED: &str = include_str!("../tests/fixtures/pr-merged-rest.json");
const PR_PANEL: &str = include_str!("../tests/fixtures/pr-panel-rest.json");
const PR_CHECKS: &str = include_str!("../tests/fixtures/pr-checks.json");
const PR_STATUSES: &str = include_str!("../tests/fixtures/pr-statuses.json");
const PR_FILES: &str = include_str!("../tests/fixtures/pr-panel-files.json");
const PR_COMMENTS: &str = include_str!("../tests/fixtures/pr-panel-comments.json");
const PR_REVIEWS: &str = include_str!("../tests/fixtures/pr-panel-reviews.json");
const PR_MERGED_CHECKS: &str = include_str!("../tests/fixtures/pr-merged-checks.json");
const PR_MERGED_STATUSES: &str = include_str!("../tests/fixtures/pr-merged-statuses.json");
const PR_MERGED_REVIEWS: &str = include_str!("../tests/fixtures/pr-merged-reviews.json");
const PR_REVIEW_COMMENTS: &str = include_str!("../tests/fixtures/pr-review-comments.json");
const PR_DIFF: &str = include_str!("../tests/fixtures/pr.diff");
const PR_TIMELINE: &str = include_str!("../tests/fixtures/pr-timeline.json");
const PR_COMMITS: &str = include_str!("../tests/fixtures/pr-commits.json");
const PR_CHECKS_FAILED: &str = include_str!("../tests/fixtures/pr-checks-failed.json");
const JOBS_FAILED: &str = include_str!("../tests/fixtures/jobs-failed.json");
const ANNOTATIONS: &str = include_str!("../tests/fixtures/annotations.json");
const ISSUE: &str = include_str!("../tests/fixtures/issue-rest.json");
const COMMIT: &str = include_str!("../tests/fixtures/commit.json");
const RUN: &str = include_str!("../tests/fixtures/run.json");
const RUN_DONE: &str = include_str!("../tests/fixtures/run-done.json");
const JOBS: &str = include_str!("../tests/fixtures/jobs.json");
const JOBS_DONE: &str = include_str!("../tests/fixtures/jobs-done.json");
const GIST: &str = include_str!("../tests/fixtures/gist.json");

const VIEW: &str = "link-1";
const PR_URL: &str = "https://github.com/northwind/parla/pull/385";
const ISSUE_URL: &str = "https://github.com/northwind/parla/issues/391";
const COMMIT_URL: &str = "https://github.com/northwind/parla/commit/c41e9b2";
const RUN_URL: &str = "https://github.com/northwind/parla/actions/runs/7700002048";
const BLOB_URL: &str = "https://github.com/northwind/parla/blob/main/crates/themes/src/theme.rs";
const GIST_URL: &str = "https://gist.github.com/mvidal/0a1b2c3d4e5f60718293a4b5c6d7e8f9";
/// The fake clock: four minutes after the fixture commit.
const NOW: &str = "2026-11-28T09:14:00Z";

type Calls = Rc<RefCell<Vec<Request>>>;

fn host() -> FakeHost {
    let fake = host_signed_out();
    crate::login::save_token("test-token").unwrap();
    fake
}

pub(crate) fn host_signed_out() -> FakeHost {
    let fake = FakeHost::from_manifest(MANIFEST);
    fake.set_now(time::parse(NOW).unwrap());
    fake.add_view(VIEW);
    load_catalog(&fake);
    fake
}

/// The plugin's English catalog, as the host would resolve it.
fn load_catalog(fake: &FakeHost) {
    load_catalog_text(fake, include_str!("../i18n/en.ftl"));
}

/// The Spanish catalog over the English one, as the host resolves it for `es`.
fn load_catalog_es(fake: &FakeHost) {
    load_catalog_text(fake, include_str!("../i18n/es.ftl"));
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

/// The fake host stands in for the official package's baked client ID.
fn with_client(fake: &FakeHost) {
    fake.set_setting("client_id", SettingValue::Text("test-client".into()));
}

fn ok(body: impl AsRef<[u8]>) -> Result<Response, Error> {
    Ok(Response {
        status: 200,
        headers: Vec::new(),
        body: body.as_ref().to_vec(),
    })
}

fn status(code: u16, body: &str, headers: Vec<(String, String)>) -> Result<Response, Error> {
    Ok(Response {
        status: code,
        headers,
        body: body.as_bytes().to_vec(),
    })
}

/// A 212-line synthetic source file: line N is `// line N`.
fn source_file() -> String {
    (1..=212).map(|i| format!("// line {i}\n")).collect()
}

fn path_of(request: &Request) -> &str {
    request
        .url
        .strip_prefix("https://api.github.com")
        .unwrap_or(&request.url)
}

fn paths(calls: &Calls) -> Vec<String> {
    calls
        .borrow()
        .iter()
        .map(|request| path_of(request).to_owned())
        .collect()
}

fn accepts_diff(request: &Request) -> bool {
    request
        .headers
        .iter()
        .any(|(name, value)| name == "accept" && value.contains("diff"))
}

/// What the REST API returns for the default fixtures.
fn api_ok(request: &Request) -> Result<Response, Error> {
    let path = path_of(request);
    if request.method == Method::Post {
        return write_ok(request);
    }
    assert_eq!(request.method, Method::Get, "{}", request.url);
    if path.starts_with("/repos/northwind/parla/pulls/") && accepts_diff(request) {
        return ok(PR_DIFF);
    }
    if path.starts_with("/repos/northwind/parla/pulls/") && path.contains("/files?") {
        return ok(PR_FILES);
    }
    if path.starts_with("/repos/northwind/parla/pulls/") && path.contains("/reviews?") {
        return ok(PR_REVIEWS);
    }
    if path.starts_with("/repos/northwind/parla/pulls/") && path.contains("/comments?") {
        return ok(PR_REVIEW_COMMENTS);
    }
    if path.starts_with("/repos/northwind/parla/pulls/") && path.contains("/commits?") {
        return ok(PR_COMMITS);
    }
    if path.ends_with("/timeline?per_page=100") {
        return ok(PR_TIMELINE);
    }
    if path.starts_with("/repos/northwind/parla/pulls/") {
        return ok(PR_PANEL);
    }
    if path.starts_with("/repos/northwind/parla/issues/391") {
        return ok(ISSUE);
    }
    if path.starts_with("/repos/northwind/parla/issues/") && path.contains("/comments?") {
        return ok(PR_COMMENTS);
    }
    if path.ends_with("/check-runs?per_page=100") {
        return ok(PR_CHECKS);
    }
    if path.ends_with("/status") {
        return ok(PR_STATUSES);
    }
    if path.ends_with("/jobs") {
        return ok(JOBS);
    }
    if path.contains("/actions/runs/") {
        return ok(RUN);
    }
    if path.starts_with("/repos/northwind/parla/commits/") {
        return ok(COMMIT);
    }
    if path.starts_with("/gists/") {
        return ok(GIST);
    }
    if path.contains("/contents/") {
        return ok(source_file());
    }
    panic!("unexpected GitHub request: {:?} {path}", request.method);
}

/// The three writes answer with what the plugin reads back.
fn write_ok(request: &Request) -> Result<Response, Error> {
    let path = path_of(request);
    if path == "/graphql" {
        return graphql_ok(request);
    }
    if path.ends_with("/reviews") {
        return ok("{}");
    }
    if path.ends_with("/comments") {
        return ok("{}");
    }
    if path == "/repos/northwind/parla/issues" {
        return ok(r#"{"html_url":"https://github.com/northwind/parla/issues/401"}"#);
    }
    panic!("unexpected GitHub write: {:?} {path}", request.method);
}

fn merged_ok(request: &Request) -> Result<Response, Error> {
    let path = path_of(request);
    if path.starts_with("/repos/northwind/parla/pulls/") && path.contains("/reviews?") {
        return ok(PR_MERGED_REVIEWS);
    }
    if path.ends_with("/check-runs?per_page=100") {
        return ok(PR_MERGED_CHECKS);
    }
    if path.ends_with("/status") {
        return ok(PR_MERGED_STATUSES);
    }
    if path.starts_with("/repos/northwind/parla/pulls/") && !accepts_diff(request) {
        return ok(PR_MERGED);
    }
    api_ok(request)
}

fn login_ok(request: &Request) -> Result<Response, Error> {
    if request.url.ends_with("/login/device/code") {
        return ok(r#"{"device_code":"device-1","user_code":"ABCD-1234",
            "verification_uri":"https://github.com/login/device",
            "expires_in":900,"interval":5}"#);
    }
    if request.url.ends_with("/login/oauth/access_token") {
        return ok(r#"{"access_token":"gho_test","token_type":"bearer","scope":"repo gist"}"#);
    }
    api_ok(request)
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
    let rendered = GithubPreviewer::render(VIEW.into(), "github".into(), url.into(), context)
        .expect("render never fails for a link");
    view::validate(&rendered.tree).expect("a valid tree");
    rendered
}

fn click(fake: &FakeHost, view: &str, id: &str) -> Result<(), Error> {
    fake.set_invocation(Invocation::UserAction);
    GithubPreviewer::view_event(view.into(), Event::Click(id.into()))
}

/// A click or Enter on a card's selectable row.
fn select_card(fake: &FakeHost, id: &str) -> Result<(), Error> {
    fake.set_invocation(Invocation::UserAction);
    GithubPreviewer::view_event(
        VIEW.into(),
        Event::Select(IndexEvent {
            node: id.into(),
            index: 0,
        }),
    )
}

fn submit(
    fake: &FakeHost,
    view: &str,
    form: &str,
    values: Vec<(&str, FieldValue)>,
) -> Result<(), Error> {
    fake.set_invocation(Invocation::UserAction);
    GithubPreviewer::view_event(
        view.into(),
        Event::Submit(SubmitEvent {
            form: form.into(),
            values: values
                .into_iter()
                .map(|(id, value)| (id.to_owned(), value))
                .collect(),
        }),
    )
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
            NodeKind::Code(c) => out.push(c.text.clone()),
            NodeKind::Callout(c) => {
                out.extend(c.title.clone());
                out.push(c.text.clone());
            }
            NodeKind::Tabs(labels) => out.extend(labels.iter().cloned()),
            NodeKind::Tree(block) => out.extend(block.entries.iter().map(|e| e.label.clone())),
            NodeKind::Avatar(a) => out.push(format!("avatar:{}", a.name)),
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
        !all.iter().any(|t| t.contains(unwanted)),
        "`{unwanted}` in {all:#?}"
    );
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

fn code_blocks(tree: &ViewTree) -> Vec<&view::CodeBlock> {
    tree.nodes
        .iter()
        .filter_map(|n| match &n.kind {
            NodeKind::Code(c) => Some(c),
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

fn last_update(fake: &FakeHost, view: &str) -> ViewTree {
    fake.ui_calls()
        .iter()
        .rev()
        .find_map(|call| match call {
            UiCall::Update { view: v, tree } if v == view => Some(tree.clone()),
            _ => None,
        })
        .expect("no ui.update for the view")
}

fn shown(fake: &FakeHost, view: &str) -> ViewTree {
    let tree = fake.view_tree(view).expect("the view has a tree");
    view::validate(&tree).unwrap();
    tree
}

fn opened_panel(fake: &FakeHost) -> (String, ViewTree) {
    fake.ui_calls()
        .iter()
        .rev()
        .find_map(|call| match call {
            UiCall::OpenPanel { view, tree, .. } => Some((view.clone(), tree.clone())),
            _ => None,
        })
        .expect("no panel was opened")
}

fn repo() -> Repo {
    Repo {
        owner: "northwind".into(),
        name: "parla".into(),
    }
}

/// Opens the panel and gives its view with the tree it ends up showing (the
/// panel opens with a loading tree and fills in).
fn open_panel(fake: &FakeHost) -> (String, ViewTree) {
    select_card(fake, "open-panel|northwind/parla|385").unwrap();
    let (view, _) = opened_panel(fake);
    let tree = shown(fake, &view);
    (view, tree)
}

fn compose_form() -> String {
    ids::compose_form(&repo(), "385")
}

fn posts(calls: &Calls) -> Vec<Request> {
    calls
        .borrow()
        .iter()
        .filter(|request| request.method == Method::Post && path_of(request) != "/graphql")
        .cloned()
        .collect()
}

fn body_of(request: &Request) -> serde_json::Value {
    serde_json::from_slice(request.body.as_deref().unwrap_or_default()).unwrap()
}

// The manifest.

fn manifest() -> toml::Table {
    MANIFEST.parse().expect("plugin.toml is not valid TOML")
}

#[test]
fn manifest_asks_for_the_api_and_no_local_program() {
    let manifest = manifest();
    assert_eq!(manifest["id"].as_str(), Some("github"));
    assert_eq!(manifest["name"].as_str(), Some("GitHub"));
    let caps = manifest["capabilities"].as_table().unwrap();
    assert!(caps.get("exec").is_none(), "the plugin runs no program");
    let hosts: Vec<&str> = caps["network"]
        .as_array()
        .unwrap()
        .iter()
        .map(|host| host.as_str().unwrap())
        .collect();
    assert_eq!(
        hosts,
        ["api.github.com", "github.com", "raw.githubusercontent.com"]
    );
    assert_eq!(caps["panel"].as_bool(), Some(true));
    assert_eq!(caps["clipboard_write"].as_bool(), Some(true));
    assert!(!caps.contains_key("workspace_read") && !caps.contains_key("workspace_write"));
    assert!(manifest.get("message_actions").is_none());

    let renderer = &manifest["renderers"].as_array().unwrap()[0];
    assert_eq!(renderer["id"].as_str(), Some("github"));
    let patterns = renderer["patterns"].as_array().unwrap();
    assert!(patterns.len() <= 16);
    assert!(
        patterns
            .iter()
            .all(|p| p.as_str().unwrap().starts_with("github.com/")
                || p.as_str().unwrap().starts_with("gist.github.com/"))
    );
    let panels: Vec<&str> = manifest["panels"]
        .as_array()
        .unwrap()
        .iter()
        .map(|panel| panel["id"].as_str().unwrap())
        .collect();
    assert_eq!(panels, ["pr", "issue", "login"]);
    let keys: Vec<&str> = manifest["settings"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| s["key"].as_str().unwrap())
        .collect();
    assert_eq!(keys, ["auto_expand", "show_code", "max_lines"]);
    assert!(
        manifest["description"]
            .as_str()
            .unwrap()
            .contains("device-flow")
    );
}

// URLs.

#[test]
fn parses_every_kind_of_link() {
    let repo = repo();
    let blob = |lines| Target::Blob {
        repo: repo.clone(),
        git_ref: "main".into(),
        path: "crates/themes/src/theme.rs".into(),
        lines,
    };
    let cases: Vec<(String, Target)> = vec![
        (
            PR_URL.into(),
            Target::Pull {
                repo: repo.clone(),
                number: "385".into(),
            },
        ),
        (
            "http://GitHub.com/northwind/parla/pull/385/?tab=x#issuecomment-1".into(),
            Target::Pull {
                repo: repo.clone(),
                number: "385".into(),
            },
        ),
        (
            ISSUE_URL.into(),
            Target::Issue {
                repo: repo.clone(),
                number: "391".into(),
            },
        ),
        (
            "https://github.com/northwind/parla/commit/C41E9B2".into(),
            Target::Commit {
                repo: repo.clone(),
                sha: "c41e9b2".into(),
            },
        ),
        (
            RUN_URL.into(),
            Target::Run {
                repo: repo.clone(),
                id: "7700002048".into(),
            },
        ),
        (REPO_URL.into(), Target::Repo { repo: repo.clone() }),
        (BLOB_URL.into(), blob(None)),
        (format!("{BLOB_URL}#L40"), blob(Some((40, 40)))),
        (format!("{BLOB_URL}#L40-L58"), blob(Some((40, 58)))),
        (format!("{BLOB_URL}#L58-L40"), blob(Some((40, 58)))),
        (
            format!("{BLOB_URL}?plain=1#L40C3-L58C10"),
            blob(Some((40, 58))),
        ),
        (format!("{BLOB_URL}#readme"), blob(None)),
        (format!("{BLOB_URL}#L0"), blob(None)),
        (
            "https://github.com/northwind/parla/blob/v1.2.0/README.md".into(),
            Target::Blob {
                repo: repo.clone(),
                git_ref: "v1.2.0".into(),
                path: "README.md".into(),
                lines: None,
            },
        ),
        (
            GIST_URL.into(),
            Target::Gist {
                owner: Some("mvidal".into()),
                id: "0a1b2c3d4e5f60718293a4b5c6d7e8f9".into(),
            },
        ),
    ];
    for (url, want) in cases {
        let got = target::parse(&url);
        assert_eq!(got.as_ref(), Some(&want), "{url}");
        assert_eq!(target::parse(&want.url()), Some(want), "{url}");
    }
}

#[test]
fn refuses_other_and_hostile_links() {
    let long = format!(
        "https://github.com/northwind/parla/pull/{}",
        "1".repeat(3000)
    );
    let cases = [
        "",
        "github.com/northwind/parla/pull/385",
        "ftp://github.com/northwind/parla/pull/385",
        "https://example.com/northwind/parla/pull/385",
        "https://github.com.evil.example/northwind/parla/pull/385",
        "https://user@github.com/northwind/parla/pull/385",
        "https://github.com:8443/northwind/parla/pull/385",
        "https://github.com/northwind",
        "https://github.com/orgs/northwind",
        "https://github.com/northwind/parla/pull/abc",
        "https://github.com/northwind/parla/pull/0385",
        "https://github.com/northwind/-R/pull/1",
        "https://github.com/northwind/parla/blob/main/../../user",
        "https://github.com/northwind/parla/blob/main/src/%2e%2e/secret",
        "https://github.com/northwind/parla/blob/-X/src/lib.rs",
        "https://gist.github.com/mvidal/not-hex",
        "https://gist.github.com/mvidal/0a1b2c/raw",
        long.as_str(),
    ];
    for url in cases {
        assert_eq!(target::parse(url), None, "{url}");
    }
}

#[test]
fn a_link_that_cannot_be_previewed_runs_nothing() {
    let fake = host();
    let calls = on_api(&fake, api_ok);
    for url in [
        "https://github.com/northwind/-R/pull/1",
        "https://github.com/northwind/parla/blob/main/%2e%2e/x",
        "https://github.com/northwind/parla/pull/1;rm",
    ] {
        let rendered = render_in(&fake, url);
        assert_text(&rendered.tree, "Cannot preview this link");
        assert!(buttons(&rendered.tree).is_empty());
    }
    assert!(calls.borrow().is_empty());
    assert!(fake.ui_calls().is_empty());
}

// Cards.

#[test]
fn pull_request_card() {
    let fake = host();
    let calls = on_api(&fake, api_ok);
    let rendered = render_in(&fake, PR_URL);
    let tree = &rendered.tree;

    assert_eq!(
        paths(&calls),
        [
            "/repos/northwind/parla/pulls/385",
            "/repos/northwind/parla/pulls/385/reviews?per_page=100",
            "/repos/northwind/parla/commits/c41e9b2f0a1b2c3d4e5f60718293a4b5c6d7e8f9/check-runs?per_page=100",
            "/repos/northwind/parla/commits/c41e9b2f0a1b2c3d4e5f60718293a4b5c6d7e8f9/status",
        ]
    );
    assert_text(tree, "northwind/parla · #385");
    assert_text(
        tree,
        "feat(themes): Parla Light and Parla Dark brand themes as defaults",
    );
    assert_text(tree, "jweber wants to merge 1 commit into main");
    assert_text(tree, "avatar:jweber");
    assert_text(tree, "+142 \u{2212}37 · 14 files");
    for label in ["themes", "design", "needs-docs"] {
        assert_text(tree, label);
    }
    assert_eq!(
        badges(tree),
        [
            ("Open".to_string(), Tone::Success),
            ("12 passed".to_string(), Tone::Success),
            ("1 failed clippy".to_string(), Tone::Danger),
            ("Changes requested".to_string(), Tone::Danger),
        ]
    );
    assert_eq!(
        buttons(tree),
        [
            (
                "copy-checkout|385".to_string(),
                "gh pr checkout 385".to_string()
            ),
            (format!("open|{PR_URL}"), "Open in browser".to_string()),
        ]
    );
    // The body is one selectable list row, so it takes focus, Enter and clicks.
    // The buttons sit outside it, so pressing one never opens the panel too.
    let list = tree
        .nodes
        .iter()
        .position(|n| matches!(&n.kind, NodeKind::List(l) if l.selectable))
        .expect("a selectable list") as u32;
    assert_eq!(
        tree.nodes[list as usize].id.as_deref(),
        Some("open-panel|northwind/parla|385")
    );
    assert_eq!(
        tree.nodes.iter().filter(|n| n.parent == Some(list)).count(),
        1
    );
    for (i, node) in tree.nodes.iter().enumerate() {
        if matches!(node.kind, NodeKind::Button(_)) {
            let mut up = tree.nodes[i].parent;
            while let Some(parent) = up {
                assert_ne!(parent, list, "a button sits inside the clickable row");
                up = tree.nodes[parent as usize].parent;
            }
        }
    }
    assert_eq!(rendered.cache_seconds, 60);
    assert!(fake.ui_calls().is_empty());
}

#[test]
fn merged_pull_request_card() {
    let fake = host();
    on_api(&fake, merged_ok);
    let rendered = render_in(&fake, PR_URL);
    assert_text(&rendered.tree, "jweber merged 3 commits into main");
    assert_eq!(
        badges(&rendered.tree),
        [
            ("Merged".to_string(), Tone::Info),
            ("1 passed".to_string(), Tone::Success),
            ("1 running".to_string(), Tone::Warning),
            ("Approved".to_string(), Tone::Success),
        ]
    );
    assert_eq!(rendered.cache_seconds, 600);
}

#[test]
fn draft_and_closed_pull_request_badges() {
    for (state, draft, badge, tone) in [
        ("open", true, "Draft", Tone::Muted),
        ("closed", false, "Closed", Tone::Danger),
        ("closed", true, "Closed", Tone::Danger),
    ] {
        let fake = host();
        let mut pr: serde_json::Value = serde_json::from_str(PR).unwrap();
        pr["state"] = state.into();
        pr["draft"] = draft.into();
        let body = pr.to_string();
        on_api(&fake, move |request| {
            if path_of(request).starts_with("/repos/northwind/parla/pulls/")
                && !path_of(request).contains("/reviews?")
                && !accepts_diff(request)
            {
                return ok(&body);
            }
            api_ok(request)
        });
        let rendered = render_in(&fake, PR_URL);
        assert_eq!(badges(&rendered.tree)[0], (badge.to_string(), tone));
    }
}

#[test]
fn issue_card() {
    let fake = host();
    let calls = on_api(&fake, api_ok);
    let rendered = render_in(&fake, ISSUE_URL);
    let tree = &rendered.tree;
    assert_eq!(paths(&calls), ["/repos/northwind/parla/issues/391"]);
    assert_text(tree, "northwind/parla · issue #391");
    assert_text(
        tree,
        "Focus ring fails 3:1 on the orange accent in dark mode",
    );
    assert_text(
        tree,
        "opened 2 hours ago by praman · 3 comments · assigned to mvidal",
    );
    assert_text(tree, "avatar:mvidal");
    assert_text(tree, "accessibility");
    assert_eq!(badges(tree), [("Open".to_string(), Tone::Success)]);
    assert_eq!(rendered.cache_seconds, 60);
}

/// The card is one selectable list row, so the host tints all of it and a
/// click opens the issue in the browser.
#[test]
fn issue_card_opens_the_issue_in_the_browser() {
    let fake = host();
    on_api(&fake, api_ok);
    let tree = render_in(&fake, ISSUE_URL).tree;
    let id = format!("open|{ISSUE_URL}");
    let list = tree
        .nodes
        .iter()
        .find(|n| matches!(&n.kind, NodeKind::List(l) if l.selectable))
        .expect("a selectable list");
    assert_eq!(list.id.as_deref(), Some(id.as_str()));
    select_card(&fake, &id).unwrap();
    assert!(
        fake.ui_calls()
            .iter()
            .any(|c| matches!(c, UiCall::OpenUrl { url } if url == ISSUE_URL))
    );
}

#[test]
fn closed_issue_without_assignees() {
    let fake = host();
    let mut issue: serde_json::Value = serde_json::from_str(ISSUE).unwrap();
    issue["state"] = "closed".into();
    issue["assignees"] = serde_json::json!([]);
    issue["user"] = serde_json::Value::Null;
    issue["created_at"] = "2026-08-02T10:00:00Z".into();
    let body = issue.to_string();
    on_api(&fake, move |request| {
        if path_of(request).starts_with("/repos/northwind/parla/issues/391") {
            return ok(&body);
        }
        api_ok(request)
    });
    let rendered = render_in(&fake, ISSUE_URL);
    assert_text(&rendered.tree, "opened on 2026-08-02 by ghost · 3 comments");
    assert_eq!(badges(&rendered.tree), [("Closed".to_string(), Tone::Info)]);
    assert_eq!(rendered.cache_seconds, 600);
}

#[test]
fn commit_card() {
    let fake = host();
    let calls = on_api(&fake, api_ok);
    let rendered = render_in(&fake, COMMIT_URL);
    let tree = &rendered.tree;
    assert_eq!(paths(&calls), ["/repos/northwind/parla/commits/c41e9b2"]);
    assert_text(tree, "northwind/parla · commit c41e9b2");
    assert_text(tree, "fix(themes): darken light focus ring to #E44A14");
    assert_text(
        tree,
        "mvidal committed 4 minutes ago · +6 \u{2212}6 in 3 files",
    );
    assert_no_text(tree, "The old value failed");
    assert_eq!(rendered.cache_seconds, 600);
}

#[test]
fn running_workflow_refreshes_until_it_is_done() {
    let fake = host();
    let done = Rc::new(RefCell::new(false));
    let is_done = done.clone();
    let calls = on_api(&fake, move |request| {
        let path = path_of(request);
        let jobs = path.ends_with("/jobs");
        match (*is_done.borrow(), jobs) {
            (false, false) => ok(RUN),
            (false, true) => ok(JOBS),
            (true, false) => ok(RUN_DONE),
            (true, true) => ok(JOBS_DONE),
        }
    });

    let rendered = render_in(&fake, RUN_URL);
    let tree = &rendered.tree;
    assert_eq!(
        paths(&calls),
        [
            "/repos/northwind/parla/actions/runs/7700002048",
            "/repos/northwind/parla/actions/runs/7700002048/jobs",
        ]
    );
    assert_text(tree, "Actions · ci.yml · run #2048");
    assert_text(tree, "· 3m 12s on fix/focus-ring");
    assert_text(tree, "1m 04s");
    assert_text(tree, "1m 04s");
    assert_eq!(
        badges(tree),
        [
            ("In progress".to_string(), Tone::Warning),
            ("Success".to_string(), Tone::Success),
            ("In progress".to_string(), Tone::Warning),
        ]
    );
    assert_eq!(rendered.cache_seconds, 60);
    assert_eq!(
        fake.ui_calls(),
        [UiCall::RefreshAfter {
            view: VIEW.into(),
            seconds: 15
        }]
    );

    assert!(fake.fire_refresh(VIEW));
    fake.advance(15_000);
    GithubPreviewer::view_event(VIEW.into(), Event::Refresh).unwrap();
    assert_text(&last_update(&fake, VIEW), "· 3m 27s on fix/focus-ring");
    assert!(fake.fire_refresh(VIEW), "a second refresh was requested");

    *done.borrow_mut() = true;
    GithubPreviewer::view_event(VIEW.into(), Event::Refresh).unwrap();
    let tree = last_update(&fake, VIEW);
    view::validate(&tree).unwrap();
    assert_eq!(
        badges(&tree),
        [
            ("Success".to_string(), Tone::Success),
            ("Success".to_string(), Tone::Success),
            ("Success".to_string(), Tone::Success),
        ]
    );
    assert_text(&tree, "· 4m 32s on fix/focus-ring");
    assert!(
        !fake.fire_refresh(VIEW),
        "a finished run asks for no refresh"
    );
}

#[test]
fn finished_workflow_card_is_cached_longer() {
    let fake = host();
    on_api(&fake, |request| {
        if path_of(request).ends_with("/jobs") {
            status(500, "server error", Vec::new())
        } else {
            ok(RUN_DONE)
        }
    });
    let rendered = render_in(&fake, RUN_URL);
    assert_eq!(
        badges(&rendered.tree),
        [("Success".to_string(), Tone::Success)]
    );
    assert_eq!(rendered.cache_seconds, 600);
    assert!(fake.ui_calls().is_empty());
}

#[test]
fn blob_card_shows_the_linked_lines() {
    let fake = host();
    let calls = on_api(&fake, api_ok);
    let rendered = render_in(&fake, &format!("{BLOB_URL}#L40-L58"));
    let tree = &rendered.tree;
    let request = &calls.borrow()[0];
    assert_eq!(
        path_of(request),
        "/repos/northwind/parla/contents/crates/themes/src/theme.rs?ref=main"
    );
    let accept = request
        .headers
        .iter()
        .find(|(name, _)| name == "accept")
        .map(|(_, value)| value.as_str());
    assert_eq!(accept, Some("application/vnd.github.raw+json"));
    assert_text(tree, "crates/themes/src/theme.rs · L40\u{2013}58");
    let code = code_blocks(tree);
    assert_eq!(code.len(), 1);
    let lines: Vec<&str> = code[0].text.lines().collect();
    assert_eq!(lines.len(), 19);
    assert_eq!(lines[0], "40  // line 40");
    assert_eq!(lines[18], "58  // line 58");
    assert_eq!(code[0].language.as_deref(), Some("rust"));
    assert_eq!(code[0].highlight, Some((1, 19)));
    assert!(!code[0].line_numbers);
    assert_text(tree, "Rust · 19 / 212 lines");
    assert!(buttons(tree).is_empty());
    assert_eq!(rendered.cache_seconds, 60);
}

#[test]
fn blob_card_without_lines_shows_the_first_ones() {
    let fake = host();
    on_api(&fake, api_ok);
    let rendered = render_in(&fake, BLOB_URL);
    let code = code_blocks(&rendered.tree);
    let lines: Vec<&str> = code[0].text.lines().collect();
    assert_eq!(lines.len(), 40);
    assert_eq!(lines[0], "// line 1");
    assert!(code[0].line_numbers);
    assert!(code[0].highlight.is_none());
    assert_text(&rendered.tree, "crates/themes/src/theme.rs");
    assert_text(&rendered.tree, "Rust · 40 / 212 lines");
    assert_eq!(
        buttons(&rendered.tree),
        [(
            format!("more|80|{BLOB_URL}"),
            "Show 40 more lines".to_string()
        )]
    );
}

#[test]
fn show_code_off_runs_nothing_for_a_blob() {
    let fake = host();
    fake.set_setting("show_code", SettingValue::Toggle(false));
    let calls = on_api(&fake, api_ok);
    let rendered = render_in(&fake, BLOB_URL);
    assert!(calls.borrow().is_empty());
    assert_text(&rendered.tree, &strings::t("code-off"));
}

#[test]
fn gist_card() {
    let fake = host();
    on_api(&fake, api_ok);
    let rendered = render_in(&fake, GIST_URL);
    let tree = &rendered.tree;
    assert_text(tree, "Gist by mvidal");
    assert_text(tree, "Contrast check for theme tokens");
    assert_text(tree, "contrast.py");
    let code = code_blocks(tree);
    assert_eq!(code.len(), 1);
    assert_eq!(code[0].language.as_deref(), Some("python"));
    assert_eq!(rendered.cache_seconds, 60);
}

// Failures and sign-in entry.

#[test]
fn plugin_text_follows_the_app_language() {
    let fake = host_signed_out();
    load_catalog_es(&fake);
    on_api(&fake, api_ok);
    let rendered = render_in(&fake, PR_URL);
    assert_text(&rendered.tree, "No has iniciado sesión en GitHub");
}

#[test]
fn not_signed_in_card_offers_sign_in_and_retry() {
    let fake = host_signed_out();
    let calls = on_api(&fake, api_ok);
    let rendered = render_in(&fake, PR_URL);
    assert!(calls.borrow().is_empty(), "no request without a token");
    assert_text(&rendered.tree, &strings::t("not-signed-in-title"));
    assert_eq!(
        buttons(&rendered.tree),
        [
            (ids::SIGN_IN.to_string(), strings::t("sign-in").to_string()),
            (format!("retry|{PR_URL}"), strings::t("retry").to_string()),
        ]
    );
}

#[test]
fn rate_limit_not_found_and_offline_cards() {
    let _fake = host_signed_out();
    for (response, wanted) in [
        (
            status(
                403,
                r#"{"message":"API rate limit exceeded"}"#,
                vec![("x-ratelimit-remaining".into(), "0".into())],
            ),
            strings::t("too-many"),
        ),
        (
            status(404, r#"{"message":"Not Found"}"#, Vec::new()),
            strings::t("not-found"),
        ),
        (Err(Error::Offline), strings::t("offline")),
    ] {
        let fake = host();
        on_api(&fake, move |_| response.clone());
        let rendered = render_in(&fake, PR_URL);
        assert_text(&rendered.tree, &wanted);
    }
}

#[test]
fn not_found_card_offers_the_authorized_app_page() {
    let fake = host();
    on_api(&fake, |_| {
        status(404, r#"{"message":"Not Found"}"#, Vec::new())
    });
    let rendered = render_in(&fake, PR_URL);
    assert!(
        buttons(&rendered.tree)
            .iter()
            .any(|(id, _)| id == ids::LOGIN_MANAGE)
    );
}

#[test]
fn a_refused_status_shows_githubs_message() {
    let fake = host();
    on_api(&fake, |_| {
        status(422, r#"{"message":"Validation Failed"}"#, Vec::new())
    });
    let rendered = render_in(&fake, PR_URL);
    assert_text(&rendered.tree, "Validation Failed");
}

#[test]
fn auto_expand_off_waits_for_a_click() {
    let fake = host();
    fake.set_setting("auto_expand", SettingValue::Toggle(false));
    let calls = on_api(&fake, api_ok);
    let rendered = render_in(&fake, PR_URL);
    assert!(calls.borrow().is_empty());
    assert_text(&rendered.tree, "Pull request northwind/parla#385");
    click(&fake, VIEW, &format!("preview|{PR_URL}")).unwrap();
    assert_eq!(calls.borrow().len(), 4);
}

// Sign-in.

#[test]
fn login_uses_the_built_in_client_id() {
    let fake = host_signed_out();
    with_client(&fake);
    let calls = on_api(&fake, login_ok);
    click(&fake, VIEW, ids::SIGN_IN).unwrap();
    let (panel, tree) = opened_panel(&fake);
    assert_text(&tree, "ABCD-1234");
    assert_text(&tree, &strings::t("login-waiting"));
    assert_eq!(
        calls
            .borrow()
            .iter()
            .filter(|request| request.url.ends_with("/login/device/code"))
            .count(),
        1
    );
    assert_eq!(
        fake.ui_calls()
            .iter()
            .filter(|call| matches!(call, UiCall::RefreshAfter { .. }))
            .count(),
        1
    );

    assert!(fake.fire_refresh(&panel));
    GithubPreviewer::view_event(panel.clone(), Event::Refresh).unwrap();
    assert!(api::signed_in());
    assert_text(&shown(&fake, &panel), &strings::t("login-signed-in-title"));
    assert_eq!(
        fake.toasts(),
        [(
            strings::t("login-signed-in-title").to_string(),
            ToastKind::Success
        )]
    );
}

#[test]
fn login_without_a_built_in_client_id_says_so() {
    let _fake = host_signed_out();
    let tree = login::not_configured().build();
    view::validate(&tree).unwrap();
    assert_text(&tree, &strings::t("login-not-configured-title"));
    assert!(buttons(&tree).iter().any(|(id, _)| id == ids::LOGIN_CLOSE));
    assert!(!buttons(&tree).iter().any(|(id, _)| id == ids::LOGIN_RETRY));
}

#[test]
fn login_pending_keeps_polling_and_slow_down_waits_longer() {
    let fake = host_signed_out();
    with_client(&fake);
    let step = Rc::new(RefCell::new(0u32));
    let current = step.clone();
    on_api(&fake, move |request| {
        if request.url.ends_with("/login/device/code") {
            return ok(r#"{"device_code":"d","user_code":"AAAA-1111",
                "verification_uri":"https://github.com/login/device",
                "expires_in":900,"interval":5}"#);
        }
        if request.url.ends_with("/login/oauth/access_token") {
            *current.borrow_mut() += 1;
            return match *current.borrow() {
                1 => ok(r#"{"error":"authorization_pending"}"#),
                2 => ok(r#"{"error":"slow_down","interval":10}"#),
                _ => ok(r#"{"access_token":"gho_test","token_type":"bearer"}"#),
            };
        }
        login_ok(request)
    });
    click(&fake, VIEW, ids::SIGN_IN).unwrap();
    let (panel, _) = opened_panel(&fake);

    assert!(fake.fire_refresh(&panel));
    GithubPreviewer::view_event(panel.clone(), Event::Refresh).unwrap();
    let last = fake.ui_calls().iter().rev().find_map(|call| match call {
        UiCall::RefreshAfter { seconds, .. } => Some(*seconds),
        _ => None,
    });
    assert_eq!(last, Some(5));

    assert!(fake.fire_refresh(&panel));
    GithubPreviewer::view_event(panel.clone(), Event::Refresh).unwrap();
    let last = fake.ui_calls().iter().rev().find_map(|call| match call {
        UiCall::RefreshAfter { seconds, .. } => Some(*seconds),
        _ => None,
    });
    assert_eq!(last, Some(10));

    assert!(fake.fire_refresh(&panel));
    GithubPreviewer::view_event(panel.clone(), Event::Refresh).unwrap();
    assert!(api::signed_in());
}

#[test]
fn login_expired_and_denied_say_so() {
    let _fake = host_signed_out();
    for (body, title) in [
        (
            r#"{"error":"expired_token"}"#,
            strings::t("login-expired-title"),
        ),
        (
            r#"{"error":"access_denied"}"#,
            strings::t("login-denied-title"),
        ),
    ] {
        let fake = host_signed_out();
        with_client(&fake);
        on_api(&fake, move |request| {
            if request.url.ends_with("/login/oauth/access_token") {
                return ok(body);
            }
            login_ok(request)
        });
        click(&fake, VIEW, ids::SIGN_IN).unwrap();
        let (panel, _) = opened_panel(&fake);
        assert!(fake.fire_refresh(&panel));
        GithubPreviewer::view_event(panel.clone(), Event::Refresh).unwrap();
        assert_text(&shown(&fake, &panel), &title);
        assert!(!api::signed_in());
    }
}

#[test]
fn sign_out_removes_the_token() {
    let fake = host();
    click(&fake, VIEW, ids::SIGN_IN).unwrap();
    let (panel, _) = opened_panel(&fake);
    assert_text(&shown(&fake, &panel), &strings::t("login-signed-in-title"));
    click(&fake, &panel, ids::LOGIN_SIGNOUT).unwrap();
    assert!(!api::signed_in());
    assert_text(&shown(&fake, &panel), &strings::t("login-signed-out-title"));
}

// Panel.

/// The panel for a pull request the fixtures describe, with `edit` applied to
/// the REST answer first.
fn open_panel_with(
    fake: &FakeHost,
    edit: impl Fn(&mut serde_json::Value) + 'static,
) -> (String, ViewTree) {
    on_api(fake, move |request| {
        let path = path_of(request);
        let is_pr = path == "/repos/northwind/parla/pulls/385" && !accepts_diff(request);
        if is_pr {
            let mut pr: serde_json::Value = serde_json::from_str(PR_PANEL).unwrap();
            edit(&mut pr);
            return ok(pr.to_string());
        }
        api_ok(request)
    });
    open_panel(fake)
}

fn files_pane_diff(tree: &ViewTree) -> Option<(String, &view::DiffBlock)> {
    tree.nodes.iter().find_map(|node| match &node.kind {
        NodeKind::Diff(block) => Some((node.id.clone().unwrap(), block)),
        _ => None,
    })
}

#[test]
fn panel_opens_with_three_tabs() {
    let fake = host();
    let calls = on_api(&fake, api_ok);
    let (panel, tree) = open_panel(&fake);
    view::validate(&tree).unwrap();
    assert_eq!(
        paths(&calls),
        [
            "/repos/northwind/parla/pulls/385",
            "/repos/northwind/parla/pulls/385/reviews?per_page=100",
            "/repos/northwind/parla/issues/385/comments?per_page=100",
            "/repos/northwind/parla/pulls/385/files?per_page=100",
            "/repos/northwind/parla/pulls/385",
            "/repos/northwind/parla/commits/c41e9b2f0a1b2c3d4e5f60718293a4b5c6d7e8f9/check-runs?per_page=100",
            "/repos/northwind/parla/commits/c41e9b2f0a1b2c3d4e5f60718293a4b5c6d7e8f9/status",
            "/repos/northwind/parla/pulls/385/comments?per_page=100",
            "/graphql",
        ]
    );
    assert_text(
        &tree,
        "feat(themes): Parla Light and Parla Dark brand themes as defaults",
    );
    assert_text(
        &tree,
        "Makes Parla Light and Parla Dark the default themes.",
    );
    assert_text(&tree, "clippy");
    assert_text(
        &tree,
        "Darker than the brand orange, but it passes 3:1. Fine by me.",
    );
    assert_text(&tree, "Please update the docs first.");
    assert_text(
        &tree,
        "Posted as you through GitHub. Parla asks before each post.",
    );
    // Removed with the redesign: the footer caption and its Refresh, the
    // Overview tab and the ghost Open on GitHub button.
    assert_no_text(&tree, "via api.github.com");
    assert_no_text(&tree, "Open on GitHub");
    assert_no_text(&tree, "Overview");
    let button_ids: Vec<String> = buttons(&tree).into_iter().map(|(id, _)| id).collect();
    assert!(!button_ids.iter().any(|id| id.starts_with("refresh-panel")));
    for wanted in ["reply", "approve", "request-changes"] {
        assert!(
            button_ids.contains(&wanted.to_string()),
            "{wanted} in {button_ids:?}"
        );
    }
    // The panel's own view is what the host holds.
    assert_eq!(
        fake.view_tree(&panel).unwrap().nodes.len(),
        tree.nodes.len()
    );
}

#[test]
fn panel_tabs_are_conversation_checks_files() {
    let fake = host();
    on_api(&fake, api_ok);
    let (_, tree) = open_panel(&fake);
    let tabs = tree.nodes.iter().find_map(|node| match &node.kind {
        NodeKind::Tabs(labels) => Some((node.id.clone().unwrap(), labels.clone())),
        _ => None,
    });
    // Three unviewed comments are not in the diff, the others are notes.
    assert_eq!(
        tabs,
        Some((
            "tab|northwind/parla|385".to_string(),
            vec![
                "Conversation 5".to_string(),
                "Checks 1".to_string(),
                "Files 14".to_string()
            ]
        ))
    );
}

#[test]
fn panel_header_has_state_badge_and_menu() {
    let fake = host();
    on_api(&fake, api_ok);
    let (_, open) = open_panel(&fake);
    let header = open.header.as_ref().expect("a header");
    assert_eq!(
        header.badge.as_ref().map(|b| (b.text.as_str(), b.tone)),
        Some(("Open", Tone::Success))
    );
    let subtitle: String = header.subtitle.iter().map(|s| s.text.as_str()).collect();
    assert_eq!(subtitle, "#385 \u{b7} feat/brand-themes \u{2192} main");
    assert!(header.subtitle.iter().any(|s| s.code && s.text == "main"));
    assert_eq!(header.actions.len(), 1);
    assert_eq!(header.actions[0].id, format!("open-browser|{PR_URL}"));
    assert!(header.actions[0].icon_only);
    assert_eq!(
        header.pop_out.as_deref(),
        Some("open-window|northwind/parla|385")
    );
    let menu: Vec<(&str, bool, bool)> = header
        .menu
        .iter()
        .map(|m| (m.id.as_str(), m.disabled, m.danger))
        .collect();
    assert_eq!(
        menu,
        [
            ("menu|northwind/parla|385|merge", true, false),
            ("menu|northwind/parla|385|draft", false, false),
            ("menu|northwind/parla|385|copy-branch", false, false),
            ("menu|northwind/parla|385|close", false, true),
        ]
    );
    assert!(header.menu[3].separator_before);
    // The fixture has no mergeable state yet: GitHub is still working it out.
    assert_eq!(
        header.menu[0].note.as_deref(),
        Some("Checking whether it can be merged")
    );

    // A clean one can be merged.
    let fake = host();
    let (_, clean) = open_panel_with(&fake, |pr| pr["mergeable_state"] = "clean".into());
    assert!(!clean.header.as_ref().unwrap().menu[0].disabled);

    // A draft cannot, and the badge says Draft.
    let fake = host();
    let (_, draft) = open_panel_with(&fake, |pr| {
        pr["draft"] = true.into();
        pr["mergeable_state"] = "clean".into();
    });
    let header = draft.header.as_ref().unwrap();
    assert_eq!(header.badge.as_ref().unwrap().text, "Draft");
    let menu: Vec<&str> = header.menu.iter().map(|m| m.id.as_str()).collect();
    assert_eq!(
        menu,
        [
            "menu|northwind/parla|385|copy-branch",
            "menu|northwind/parla|385|close",
        ]
    );
}

fn first_path(tree: &ViewTree) -> String {
    files_pane_diff(tree)
        .expect("a diff")
        .1
        .title
        .clone()
        .unwrap()
}

#[test]
fn file_next_wraps_to_first() {
    let fake = host();
    on_api(&fake, api_ok);
    let (panel, tree) = open_panel(&fake);
    let (_, block) = files_pane_diff(&tree).unwrap();
    assert_eq!(block.title.as_deref(), Some("assets/themes/parla.json"));
    // Next from the first file goes to the second, the last wraps around.
    click(&fake, &panel, "file-next|northwind/parla|385|0").unwrap();
    let shown = fake.view_tree(&panel).unwrap();
    assert_eq!(first_path(&shown), "crates/settings/src/model.rs");
    click(&fake, &panel, "file-next|northwind/parla|385|2").unwrap();
    assert_eq!(
        first_path(&fake.view_tree(&panel).unwrap()),
        "assets/themes/parla.json"
    );
    click(&fake, &panel, "file-prev|northwind/parla|385|0").unwrap();
    // The last file is a binary: no diff node, its name and a caption.
    let last = fake.view_tree(&panel).unwrap();
    assert!(files_pane_diff(&last).is_none());
    assert_text(&last, "docs/design/logo.png");
    view::validate(&last).unwrap();
}

#[test]
fn the_file_select_picks_a_file() {
    let fake = host();
    on_api(&fake, api_ok);
    let (panel, tree) = open_panel(&fake);
    let options = tree.nodes.iter().find_map(|node| match &node.kind {
        NodeKind::Select(select) if node.id.as_deref() == Some("file-select") => {
            Some(select.options.clone())
        }
        _ => None,
    });
    let options = options.expect("a file select");
    assert_eq!(options.len(), 3);
    assert_eq!(options[1].value, "file|northwind/parla|385|1");
    fake.set_invocation(Invocation::UserAction);
    GithubPreviewer::view_event(
        panel.clone(),
        Event::Change(view::ChangeEvent {
            node: "file-select".into(),
            value: FieldValue::Choice(options[1].value.clone()),
        }),
    )
    .unwrap();
    assert_eq!(
        first_path(&fake.view_tree(&panel).unwrap()),
        "crates/settings/src/model.rs"
    );
}

#[test]
fn review_comment_maps_to_hunk_note() {
    let diff = "diff --git a/a.rs b/a.rs\n--- a/a.rs\n+++ b/a.rs\n@@ -10,5 +20,6 @@ fn f()\n ctx\n+new\n+second\n ctx\n-old\n ctx\n";
    let files = panel::parse_diff(diff);
    let comment = |line, side: &str| api::ReviewComment {
        path: "a.rs".into(),
        line: Some(line),
        side: side.into(),
        author: "mvidal".into(),
        body: "here".into(),
        created: "2026-11-28T09:00:00Z".into(),
    };
    // New line 22 is the second line added: index 2.
    assert_eq!(
        panel::locate(&files[0], &comment(22, "RIGHT")),
        Some((0, 2))
    );
    // The removed line is old line 12.
    assert_eq!(panel::locate(&files[0], &comment(12, "LEFT")), Some((0, 4)));
    assert_eq!(panel::locate(&files[0], &comment(99, "RIGHT")), None);

    // End to end: the fixture's comment lands on the added line of the diff.
    let fake = host();
    on_api(&fake, api_ok);
    let (_, tree) = open_panel(&fake);
    let (_, block) = files_pane_diff(&tree).unwrap();
    let notes = &block.hunks[0].notes;
    assert_eq!(notes.len(), 1);
    assert_eq!(notes[0].line, 2);
    assert_eq!(notes[0].author, "mvidal");
    assert_eq!(notes[0].body, "Why rename the theme here?");
    assert_eq!(notes[0].when, "24 minutes ago");
}

#[test]
fn unmapped_comment_goes_to_conversation() {
    let fake = host();
    on_api(&fake, api_ok);
    let (_, tree) = open_panel(&fake);
    // A file that is not in the diff, and an outdated line.
    assert_text(&tree, "This file is not in the diff any more.");
    assert_text(&tree, "The line this was on has changed.");
    assert!(
        texts(&tree)
            .iter()
            .any(|t| t.starts_with("commented on docs/gone.md"))
    );
    // The mapped one is a note, not a conversation entry.
    let in_conversation = texts(&tree)
        .iter()
        .any(|t| t == "Why rename the theme here?");
    assert!(!in_conversation);
}

#[test]
fn panel_tree_validates() {
    let fake = host();
    on_api(&fake, |request| {
        let path = path_of(request);
        if accepts_diff(request) {
            let mut diff = String::new();
            for i in 0..60 {
                diff.push_str(&format!(
                    "diff --git a/src/f{i}.rs b/src/f{i}.rs\n--- a/src/f{i}.rs\n+++ b/src/f{i}.rs\n@@ -1,2 +1,2 @@\n-old {i}\n+new {i}\n ctx\n"
                ));
            }
            return ok(diff);
        }
        if path == "/repos/northwind/parla/pulls/385" {
            let mut pr: serde_json::Value = serde_json::from_str(PR_PANEL).unwrap();
            pr["changed_files"] = 60.into();
            return ok(pr.to_string());
        }
        api_ok(request)
    });
    let (panel, tree) = open_panel(&fake);
    view::validate(&tree).unwrap();
    for _ in 0..60 {
        click(&fake, &panel, "file-next|northwind/parla|385|0").unwrap();
        view::validate(&fake.view_tree(&panel).unwrap()).unwrap();
    }
    assert!(tree.nodes.len() <= view::MAX_NODES);
    assert!(view::size(&tree) <= view::MAX_BYTES);
}

#[test]
fn too_large_file_shows_notice() {
    let fake = host();
    on_api(&fake, |request| {
        if accepts_diff(request) {
            let mut diff = String::from(
                "diff --git a/big.rs b/big.rs\n--- a/big.rs\n+++ b/big.rs\n@@ -1,1 +1,2000 @@\n",
            );
            for i in 0..2_000 {
                diff.push_str(&format!("+line {i}\n"));
            }
            return ok(diff);
        }
        api_ok(request)
    });
    let (_, tree) = open_panel(&fake);
    view::validate(&tree).unwrap();
    assert!(files_pane_diff(&tree).is_none(), "no broken diff");
    assert_text(
        &tree,
        "The diff of this file is too large to show here. Open the pull request in the browser to see it.",
    );
    assert!(
        buttons(&tree)
            .iter()
            .any(|(id, _)| id == &format!("open|{PR_URL}"))
    );
}

#[test]
fn files_over_the_cap_say_so() {
    let fake = host();
    on_api(&fake, |request| {
        let path = path_of(request);
        if path == "/repos/northwind/parla/pulls/385" && !accepts_diff(request) {
            let mut pr: serde_json::Value = serde_json::from_str(PR_PANEL).unwrap();
            pr["changed_files"] = 450.into();
            return ok(pr.to_string());
        }
        api_ok(request)
    });
    let (_, tree) = open_panel(&fake);
    assert_text(
        &tree,
        "Showing the first 3 of 450 files. Open the pull request in the browser to see the rest.",
    );
}

#[test]
fn menu_writes_confirm_first() {
    let fake = host();
    let calls = on_api(&fake, |request| {
        let path = path_of(request);
        if path == "/repos/northwind/parla/pulls/385" && request.method == Method::Patch {
            return ok("{}");
        }
        if path == "/repos/northwind/parla/pulls/385" && !accepts_diff(request) {
            let mut pr: serde_json::Value = serde_json::from_str(PR_PANEL).unwrap();
            pr["mergeable_state"] = "clean".into();
            return ok(pr.to_string());
        }
        api_ok(request)
    });
    let (panel, _) = open_panel(&fake);
    let writes = |calls: &Calls| {
        calls
            .borrow()
            .iter()
            .filter(|r| r.method != Method::Get && path_of(r) != "/graphql")
            .count()
    };
    click(&fake, &panel, "menu|northwind/parla|385|close").unwrap();
    assert_eq!(writes(&calls), 0, "the menu click wrote");
    let tree = fake.view_tree(&panel).unwrap();
    assert!(
        callouts(&tree).iter().any(
            |(tone, text)| *tone == Tone::Danger && text.starts_with("Closes the pull request")
        )
    );
    click(&fake, &panel, "menu-cancel").unwrap();
    assert_eq!(writes(&calls), 0);
    click(&fake, &panel, "menu|northwind/parla|385|close").unwrap();
    click(&fake, &panel, "menu-confirm|northwind/parla|385|close").unwrap();
    assert_eq!(writes(&calls), 1);
    assert_eq!(
        fake.toasts(),
        [("Pull request closed".to_string(), ToastKind::Success)]
    );
}

#[test]
fn pop_out_opens_a_window() {
    let fake = host();
    on_api(&fake, api_ok);
    open_panel(&fake);
    click(&fake, VIEW, "open-window|northwind/parla|385").unwrap();
    assert!(
        fake.ui_calls()
            .iter()
            .any(|call| matches!(call, UiCall::OpenWindow { .. }))
    );
}

#[test]
fn panel_tab_change_runs_nothing_and_refresh_loads_again() {
    let fake = host();
    let calls = on_api(&fake, api_ok);
    let (panel, _) = open_panel(&fake);
    let before = calls.borrow().len();
    for index in [1, 2, 3, 0] {
        GithubPreviewer::view_event(
            panel.clone(),
            Event::Tab(IndexEvent {
                node: "tab|northwind/parla|385".into(),
                index,
            }),
        )
        .unwrap();
    }
    assert_eq!(calls.borrow().len(), before, "a tab change loaded data");

    fake.advance(60_000);
    fake.advance(60_000);
    click(&fake, &panel, "refresh-panel|northwind/parla|385").unwrap();
    assert_eq!(calls.borrow().len(), before * 2);

    // Another pull request reuses the open panel.
    select_card(&fake, "open-panel|northwind/parla|77").unwrap();
    assert_eq!(
        fake.ui_calls()
            .iter()
            .filter(|call| matches!(call, UiCall::OpenPanel { .. }))
            .count(),
        1
    );
}

#[test]
fn panel_without_a_diff_still_opens() {
    let fake = host();
    on_api(&fake, |request| {
        if accepts_diff(request) {
            return status(404, r#"{"message":"Not Found"}"#, Vec::new());
        }
        api_ok(request)
    });
    let (_, tree) = open_panel(&fake);
    view::validate(&tree).unwrap();
    assert_text(&tree, &strings::t("diff-unavailable"));
}

#[test]
fn panel_shows_a_failure_with_retry() {
    let fake = host();
    on_api(&fake, |_| {
        status(404, r#"{"message":"Not Found"}"#, Vec::new())
    });
    let (panel, tree) = open_panel(&fake);
    assert_text(&tree, &strings::t("not-found"));
    assert!(
        buttons(&tree)
            .iter()
            .any(|(id, _)| id == "refresh-panel|northwind/parla|385")
    );
    assert!(fake.view_tree(&panel).is_some());
}

// Writes, always after the plugin's confirmation step.

#[test]
fn reply_needs_confirmation_then_posts() {
    let fake = host();
    let calls = on_api(&fake, api_ok);
    let (panel, _) = open_panel(&fake);
    let before = posts(&calls).len();

    submit(
        &fake,
        &panel,
        &compose_form(),
        vec![
            (ids::BODY, FieldValue::Text("Looks good".into())),
            (ids::REPLY, FieldValue::Toggle(true)),
        ],
    )
    .unwrap();
    assert_eq!(posts(&calls).len(), before, "the first press posted");
    let tree = shown(&fake, &panel);
    assert!(
        callouts(&tree)
            .iter()
            .any(|(tone, text)| *tone == Tone::Warning && *text == strings::t("confirm-reply"))
    );

    let confirm = crate::ids::confirm_form(&repo(), "385", ids::Post::Reply);
    submit(
        &fake,
        &panel,
        &confirm,
        vec![
            (ids::BODY, FieldValue::Text("Looks good".into())),
            (ids::POST_CONFIRM, FieldValue::Toggle(true)),
        ],
    )
    .unwrap();
    let writes = posts(&calls);
    assert_eq!(writes.len(), 1);
    assert_eq!(
        path_of(&writes[0]),
        "/repos/northwind/parla/issues/385/comments"
    );
    assert_eq!(body_of(&writes[0])["body"], "Looks good");
    assert_eq!(
        fake.toasts(),
        [(strings::t("reply-posted").to_string(), ToastKind::Success)]
    );
}

#[test]
fn cancel_keeps_the_text_and_posts_nothing() {
    let fake = host();
    let calls = on_api(&fake, api_ok);
    let (panel, _) = open_panel(&fake);
    submit(
        &fake,
        &panel,
        &compose_form(),
        vec![
            (ids::BODY, FieldValue::Text("Not yet".into())),
            (ids::REPLY, FieldValue::Toggle(true)),
        ],
    )
    .unwrap();
    let confirm = crate::ids::confirm_form(&repo(), "385", ids::Post::Reply);
    submit(
        &fake,
        &panel,
        &confirm,
        vec![
            (ids::BODY, FieldValue::Text("Not yet".into())),
            (ids::POST_CANCEL, FieldValue::Toggle(true)),
        ],
    )
    .unwrap();
    assert!(posts(&calls).is_empty());
    let tree = shown(&fake, &panel);
    assert!(buttons(&tree).iter().any(|(id, _)| id == ids::REPLY));
}

#[test]
fn empty_reply_and_request_changes_without_text_run_nothing() {
    let fake = host();
    let calls = on_api(&fake, api_ok);
    let (panel, _) = open_panel(&fake);
    submit(
        &fake,
        &panel,
        &compose_form(),
        vec![(ids::REPLY, FieldValue::Toggle(true))],
    )
    .unwrap();
    assert!(posts(&calls).is_empty());
    submit(
        &fake,
        &panel,
        &compose_form(),
        vec![(ids::REQUEST_CHANGES, FieldValue::Toggle(true))],
    )
    .unwrap();
    assert!(posts(&calls).is_empty());
    assert_text(&shown(&fake, &panel), &strings::t("write-first"));
}

#[test]
fn approval_posts_a_review_after_confirmation() {
    let fake = host();
    let calls = on_api(&fake, api_ok);
    let (panel, _) = open_panel(&fake);
    submit(
        &fake,
        &panel,
        &compose_form(),
        vec![
            (ids::BODY, FieldValue::Text("Ship it".into())),
            (ids::APPROVE, FieldValue::Toggle(true)),
        ],
    )
    .unwrap();
    let confirm = crate::ids::confirm_form(&repo(), "385", ids::Post::Review(Review::Approve));
    submit(
        &fake,
        &panel,
        &confirm,
        vec![
            (ids::BODY, FieldValue::Text("Ship it".into())),
            (ids::POST_CONFIRM, FieldValue::Toggle(true)),
        ],
    )
    .unwrap();
    let writes = posts(&calls);
    assert_eq!(writes.len(), 1);
    assert_eq!(
        path_of(&writes[0]),
        "/repos/northwind/parla/pulls/385/reviews"
    );
    assert_eq!(body_of(&writes[0])["event"], "APPROVE");
    assert_eq!(body_of(&writes[0])["body"], "Ship it");
}

#[test]
fn a_refused_write_shows_the_reason_and_keeps_the_text() {
    let fake = host();
    on_api(&fake, |request| {
        if request.method == Method::Post && path_of(request) != "/graphql" {
            return status(
                422,
                r#"{"message":"Can not approve your own pull request"}"#,
                Vec::new(),
            );
        }
        api_ok(request)
    });
    let (panel, _) = open_panel(&fake);
    submit(
        &fake,
        &panel,
        &compose_form(),
        vec![(ids::APPROVE, FieldValue::Toggle(true))],
    )
    .unwrap();
    let confirm = crate::ids::confirm_form(&repo(), "385", ids::Post::Review(Review::Approve));
    submit(
        &fake,
        &panel,
        &confirm,
        vec![(ids::POST_CONFIRM, FieldValue::Toggle(true))],
    )
    .unwrap();
    let tree = shown(&fake, &panel);
    assert_text(&tree, "Can not approve your own pull request");
    assert!(buttons(&tree).iter().any(|(id, _)| id == ids::APPROVE));
}

#[test]
fn render_click_and_refresh_never_post() {
    let fake = host();
    let calls = on_api(&fake, api_ok);
    let _ = render_in(&fake, PR_URL);
    let (panel, _) = open_panel(&fake);
    GithubPreviewer::view_event(panel.clone(), Event::Refresh).unwrap();
    click(&fake, &panel, "refresh-panel|northwind/parla|385").unwrap();
    assert!(posts(&calls).is_empty());
}

#[test]
fn form_ids_with_a_bad_slug_or_number_are_ignored() {
    let fake = host();
    let calls = on_api(&fake, api_ok);
    let (panel, _) = open_panel(&fake);
    for form in [
        "compose-form|northwind/-R|385",
        "compose-form|northwind/parla|0385",
        "compose-confirm|northwind/parla|385|delete",
        "compose-confirm|northwind/parla|385|reply|extra",
    ] {
        submit(
            &fake,
            &panel,
            form,
            vec![(ids::REPLY, FieldValue::Toggle(true))],
        )
        .unwrap();
    }
    assert!(posts(&calls).is_empty());
}

// Issue form and its confirmation.

fn draft_event(text: &str, link: &str, urls: &[&str]) -> Event {
    let mut values = vec![
        (ids::ISSUE_TEXT.to_string(), FieldValue::Text(text.into())),
        (ids::ISSUE_LINK.to_string(), FieldValue::Text(link.into())),
    ];
    values.extend(
        urls.iter()
            .map(|url| (ids::ISSUE_URL.to_string(), FieldValue::Text((*url).into()))),
    );
    Event::Submit(SubmitEvent {
        form: ids::ISSUE_DRAFT.into(),
        values,
    })
}

fn open_issue_form(fake: &FakeHost, text: &str, urls: &[&str]) -> (String, ViewTree) {
    fake.set_invocation(Invocation::UserAction);
    GithubPreviewer::view_event(VIEW.into(), draft_event(text, "", urls)).unwrap();
    opened_panel(fake)
}

fn input_value(tree: &ViewTree, id: &str) -> Option<String> {
    tree.nodes.iter().find_map(|node| match &node.kind {
        NodeKind::Input(input) if node.id.as_deref() == Some(id) => Some(input.value.clone()),
        NodeKind::Textarea(input) if node.id.as_deref() == Some(id) => Some(input.value.clone()),
        _ => None,
    })
}

#[test]
fn the_issue_form_is_prefilled_from_the_message() {
    let fake = host();
    let (_, tree) = open_issue_form(
        &fake,
        "Crash on start\n\nSteps:\n1. Open",
        &["https://github.com/northwind/parla/pull/385"],
    );
    assert_eq!(
        input_value(&tree, ids::ISSUE_TITLE).as_deref(),
        Some("Crash on start")
    );
    assert_eq!(
        input_value(&tree, ids::ISSUE_BODY).as_deref(),
        Some("Crash on start\n\nSteps:\n1. Open")
    );
}

#[test]
fn create_issue_needs_confirmation_then_posts() {
    let fake = host();
    let calls = on_api(&fake, api_ok);
    let (panel, _) = open_issue_form(&fake, "Crash on start", &[]);
    let values = vec![
        (
            ids::ISSUE_REPO_TYPED,
            FieldValue::Text("northwind/parla".into()),
        ),
        (ids::ISSUE_TITLE, FieldValue::Text("Crash on start".into())),
        (
            ids::ISSUE_BODY,
            FieldValue::Text("Steps to reproduce".into()),
        ),
        (ids::ISSUE_CREATE, FieldValue::Toggle(true)),
    ];
    submit(&fake, &panel, ids::ISSUE_FORM, values).unwrap();
    assert!(posts(&calls).is_empty(), "the first press created an issue");
    let tree = shown(&fake, &panel);
    assert_text(&tree, &strings::t("confirm-issue"));

    let values = vec![
        (
            ids::ISSUE_REPO_TYPED,
            FieldValue::Text("northwind/parla".into()),
        ),
        (ids::ISSUE_TITLE, FieldValue::Text("Crash on start".into())),
        (
            ids::ISSUE_BODY,
            FieldValue::Text("Steps to reproduce".into()),
        ),
        (ids::ISSUE_CONFIRM, FieldValue::Toggle(true)),
    ];
    submit(&fake, &panel, ids::ISSUE_CONFIRM_FORM, values).unwrap();
    let writes = posts(&calls);
    assert_eq!(writes.len(), 1);
    assert_eq!(path_of(&writes[0]), "/repos/northwind/parla/issues");
    assert_eq!(body_of(&writes[0])["title"], "Crash on start");
    assert_eq!(body_of(&writes[0])["body"], "Steps to reproduce");
    assert_text(
        &shown(&fake, &panel),
        "https://github.com/northwind/parla/issues/401",
    );
}

#[test]
fn an_empty_issue_field_asks_again_and_an_empty_repo_posts_nothing() {
    let fake = host();
    let calls = on_api(&fake, api_ok);
    let (panel, _) = open_issue_form(&fake, "Crash on start", &[]);
    submit(
        &fake,
        &panel,
        ids::ISSUE_FORM,
        vec![
            (ids::ISSUE_TITLE, FieldValue::Text("Crash on start".into())),
            (ids::ISSUE_CREATE, FieldValue::Toggle(true)),
        ],
    )
    .unwrap();
    assert!(posts(&calls).is_empty());
    assert_text(&shown(&fake, &panel), &strings::t("issue-repo-first"));
}

// Pure helpers.

#[test]
fn timestamps() {
    let _fake = host_signed_out();
    assert_eq!(time::parse("1970-01-01T00:00:00Z"), Some(0));
    assert_eq!(time::parse("2000-03-01T00:00:00Z"), Some(951_868_800_000));
    assert_eq!(
        time::parse("2026-11-28T09:14:00.123Z"),
        time::parse("2026-11-28T10:14:00+01:00")
    );
    for bad in [
        "",
        "yesterday",
        "2026-13-01T00:00:00Z",
        "2026-11-28 09:14",
        "2026-11-28T09:14:00",
    ] {
        assert_eq!(time::parse(bad), None, "{bad}");
    }
    let now = time::parse(NOW);
    assert_eq!(time::relative(now, "2026-11-28T09:13:30Z"), "just now");
    assert_eq!(time::relative(now, "2026-11-28T09:13:00Z"), "1 minute ago");
    assert_eq!(time::relative(now, "2026-11-28T08:14:00Z"), "1 hour ago");
    assert_eq!(time::relative(now, "2026-11-25T09:14:00Z"), "3 days ago");
    assert_eq!(time::relative(now, "2026-09-01T09:14:00Z"), "on 2026-09-01");
    assert_eq!(time::relative(now, "2026-11-28T09:20:00Z"), "just now");
    assert_eq!(
        time::relative(None, "2026-11-28T09:13:00Z"),
        "on 2026-11-28"
    );
    assert_eq!(time::relative(now, "soon"), "");
    assert_eq!(strings::duration(45), "45s");
    assert_eq!(strings::duration(64), "1m 04s");
    assert_eq!(strings::duration(3_725), "1h 02m");
}

#[test]
fn languages_by_extension() {
    let _fake = host_signed_out();
    assert_eq!(
        cards::language("src/theme.rs"),
        ("Rust".to_string(), Some("rust"))
    );
    assert_eq!(
        cards::language("a/b/Dockerfile"),
        ("Dockerfile".to_string(), Some("dockerfile"))
    );
    assert_eq!(
        cards::language("x.TSX"),
        ("TypeScript".to_string(), Some("tsx"))
    );
    assert_eq!(cards::language("LICENSE"), (strings::t("plain-text"), None));
    assert_eq!(
        cards::language("notes.unknown"),
        (strings::t("plain-text"), None)
    );
}

#[test]
fn diff_parser_reads_git_output() {
    let files = panel::parse_diff(PR_DIFF);
    assert_eq!(files.len(), 3);
    assert_eq!(files[0].path, "assets/themes/parla.json");
    assert_eq!(files[0].hunks.len(), 1);
    assert_eq!(files[0].hunks[0].header, "@@ -3,8 +3,9 @@ \"themes\": [");
    assert_eq!(files[0].hunks[0].lines.len(), 7);
    assert_eq!(files[0].hunks[0].lines[1].kind, view::DiffLineKind::Removed);
    assert_eq!(
        files[0].hunks[0].lines[1].text,
        "      \"name\": \"Paper\","
    );
    assert_eq!(files[1].hunks[0].lines.len(), 2);
    assert!(files[2].binary);
}

#[test]
fn panel_render_states_are_valid_trees() {
    let _fake = host();
    let base: serde_json::Value = serde_json::from_str(PR_PANEL).unwrap();
    for body in [
        "",
        "Short body",
        &"long ".repeat(20_000),
        "## Heading\n\n```rust\nlet x = 1;\n```\n",
    ] {
        let mut pr = base.clone();
        pr["body"] = body.into();
        let data = panel::PanelData::new(pr, Some(PR_DIFF), Vec::new(), Default::default());
        let tree = panel::panel(&data, &repo(), "385");
        view::validate(&tree).unwrap();
        assert!(tree.nodes.len() <= view::MAX_NODES);
        assert!(view::size(&tree) <= view::MAX_BYTES);
    }
    for failure in [
        Failure::NotSignedIn,
        Failure::Offline,
        Failure::TooMany,
        Failure::TooLarge,
        Failure::NotFound,
        Failure::Status(500),
        Failure::Refused("no".into()),
    ] {
        let card = cards::failure(&failure, "retry".into());
        view::validate(&card.tree.build()).unwrap();
    }
}

// Progress, progressive open and the conditional-request cache (PAR-030).

const PR_TITLE: &str = "feat(themes): Parla Light and Parla Dark brand themes as defaults";

fn has_skeleton(tree: &ViewTree) -> bool {
    tree.nodes
        .iter()
        .any(|node| matches!(node.kind, NodeKind::Skeleton))
}

fn has_diff(tree: &ViewTree) -> bool {
    tree.nodes
        .iter()
        .any(|node| matches!(node.kind, NodeKind::Diff(_)))
}

/// The trees the host was given for `view`, in order.
fn trees_for(fake: &FakeHost, view: &str) -> Vec<ViewTree> {
    fake.ui_calls()
        .into_iter()
        .filter_map(|call| match call {
            UiCall::OpenPanel { view: v, tree, .. } | UiCall::Update { view: v, tree }
                if v == view =>
            {
                Some(tree)
            }
            _ => None,
        })
        .collect()
}

fn steps(fake: &FakeHost, view: &str) -> Vec<Option<String>> {
    fake.progress()
        .into_iter()
        .filter(|(v, _)| v == view)
        .map(|(_, step)| step)
        .collect()
}

#[test]
fn opening_the_panel_shows_progress_steps_in_order() {
    let fake = host();
    on_api(&fake, api_ok);
    let (panel, _) = open_panel(&fake);
    assert_eq!(
        steps(&fake, &panel),
        vec![
            Some("Loading pull request #385…".to_string()),
            Some("Loading 14 changed files…".to_string()),
            None
        ]
    );
}

#[test]
fn the_header_renders_before_the_files() {
    let fake = host();
    on_api(&fake, api_ok);
    let (panel, _) = open_panel(&fake);
    let trees = trees_for(&fake, &panel);
    assert_eq!(
        trees.len(),
        4,
        "loading, header, files and checks, then the review comments"
    );
    assert!(has_skeleton(&trees[0]));
    assert_no_text(&trees[0], PR_TITLE);
    assert_text(&trees[1], PR_TITLE);
    assert!(has_skeleton(&trees[1]), "Files and Checks are skeletons");
    assert!(!has_diff(&trees[1]));
    assert!(has_diff(&trees[2]));
    assert!(!has_skeleton(&trees[2]));
    assert!(has_diff(&trees[3]) && !has_skeleton(&trees[3]));
    for tree in &trees {
        view::validate(tree).unwrap();
    }
}

#[test]
fn requests_run_in_two_waves() {
    let fake = host();
    on_api(&fake, api_ok);
    open_panel(&fake);
    let base = "https://api.github.com/repos/northwind/parla";
    let batches = fake.http_batches();
    assert_eq!(batches.len(), 2, "{batches:#?}");
    assert_eq!(
        batches[0],
        vec![
            format!("{base}/pulls/385"),
            format!("{base}/pulls/385/reviews?per_page=100"),
            format!("{base}/issues/385/comments?per_page=100"),
        ]
    );
    assert_eq!(batches[1].len(), 4);
    assert!(batches[1][0].contains("/pulls/385/files?"));
    assert!(batches[1][1].ends_with("/pulls/385"), "the diff");
    assert!(batches[1][2].contains("/check-runs"));
    assert!(batches[1][3].ends_with("/status"));
}

#[test]
fn a_failed_pull_request_shows_retry_and_clears_progress() {
    let fake = host();
    on_api(&fake, |_| {
        status(404, r#"{"message":"Not Found"}"#, Vec::new())
    });
    let (panel, _) = open_panel(&fake);
    let tree = fake.view_tree(&panel).unwrap();
    assert!(
        buttons(&tree)
            .iter()
            .any(|(id, label)| id == "refresh-panel|northwind/parla|385" && label == "Retry")
    );
    assert_eq!(steps(&fake, &panel).last(), Some(&None));
    assert_eq!(fake.http_batches().len(), 1, "no second wave");
}

#[test]
fn refresh_keeps_the_content_and_says_updating() {
    let fake = host();
    on_api(&fake, api_ok);
    let (panel, _) = open_panel(&fake);
    let before = trees_for(&fake, &panel).len();
    let steps_before = steps(&fake, &panel).len();
    click(&fake, &panel, "refresh-panel|northwind/parla|385").unwrap();
    let trees = trees_for(&fake, &panel);
    assert_eq!(trees.len(), before + 1, "one final update");
    assert!(!has_skeleton(&trees[before]));
    assert!(has_diff(&trees[before]));
    assert_eq!(
        steps(&fake, &panel)[steps_before..],
        [Some("Updating…".to_string()), None]
    );
    assert_eq!(fake.http_batches().len(), 4);
}

#[test]
fn posting_says_posting_then_updating() {
    let fake = host();
    on_api(&fake, api_ok);
    let (panel, _) = open_panel(&fake);
    let steps_before = steps(&fake, &panel).len();
    let confirm = ids::confirm_form(&repo(), "385", ids::Post::Reply);
    submit(
        &fake,
        &panel,
        &confirm,
        vec![
            (ids::BODY, FieldValue::Text("Looks good".into())),
            (ids::POST_CONFIRM, FieldValue::Toggle(true)),
        ],
    )
    .unwrap();
    assert_eq!(
        steps(&fake, &panel)[steps_before..],
        [
            Some("Posting…".to_string()),
            Some("Updating…".to_string()),
            None
        ]
    );
}

fn etag_api(request: &Request) -> Result<Response, Error> {
    let mut response = api_ok(request)?;
    response
        .headers
        .push(("etag".into(), format!("\"{}\"", path_of(request))));
    Ok(response)
}

fn if_none_match(request: &Request) -> Option<&str> {
    request
        .headers
        .iter()
        .find(|(name, _)| name == "if-none-match")
        .map(|(_, value)| value.as_str())
}

#[test]
fn a_second_load_sends_the_etag_and_a_304_gives_the_same_tree() {
    let fake = host();
    let calls = on_api(&fake, etag_api);
    let (panel, _) = open_panel(&fake);
    let first = shown(&fake, &panel);
    assert!(
        calls.borrow().iter().all(|r| if_none_match(r).is_none()),
        "nothing cached yet"
    );
    let first_requests = calls.borrow().len();
    let calls = on_api(&fake, |request| {
        if path_of(request) == "/graphql" {
            // A POST: never cached.
            graphql_ok(request)
        } else if if_none_match(request).is_some() {
            status(304, "", Vec::new())
        } else {
            panic!("unconditional request: {}", request.url)
        }
    });
    click(&fake, &panel, "refresh-panel|northwind/parla|385").unwrap();
    assert_eq!(calls.borrow().len(), first_requests);
    let again = shown(&fake, &panel);
    assert_eq!(texts(&again).len(), texts(&first).len());
    assert_eq!(texts(&again), texts(&first));
    let diff_request = calls
        .borrow()
        .iter()
        .find(|r| accepts_diff(r))
        .cloned()
        .unwrap();
    assert_eq!(
        if_none_match(&diff_request),
        Some("\"/repos/northwind/parla/pulls/385\""),
        "the diff and the JSON of one URL are cached apart"
    );
}

#[test]
fn errors_are_not_cached() {
    let fake = host();
    let calls = on_api(&fake, |request| {
        let mut response = status(404, r#"{"message":"Not Found"}"#, Vec::new())?;
        response.headers.push(("etag".into(), "\"x\"".into()));
        let _ = request;
        Ok(response)
    });
    open_panel(&fake);
    let first = calls.borrow().len();
    open_panel(&fake);
    assert!(
        calls.borrow()[first..]
            .iter()
            .all(|r| if_none_match(r).is_none())
    );
}

#[test]
fn the_cache_drops_the_oldest_entry_first() {
    let mut cache = api::Cache::default();
    for n in 0..(api::CACHE_ENTRIES + 2) {
        cache.put(format!("u{n}"), "\"e\"".into(), vec![0; 10]);
    }
    assert_eq!(cache.len(), api::CACHE_ENTRIES);
    assert!(cache.get("u0").is_none());
    assert!(cache.get("u1").is_none());
    assert!(cache.get("u2").is_some());
    // The byte bound counts too.
    let mut cache = api::Cache::default();
    let body = api::CACHE_BODY_MAX;
    for key in ["a", "b", "c", "d"] {
        cache.put(key.into(), "\"e\"".into(), vec![0; body]);
    }
    assert_eq!(cache.len(), 4);
    cache.put("e".into(), "\"e\"".into(), vec![0; body]);
    assert!(cache.get("a").is_none());
    assert!(cache.get("e").is_some());
}

#[test]
fn a_body_over_the_per_body_cap_is_not_cached() {
    assert_eq!(api::CACHE_BYTES, 1024 * 1024);
    assert_eq!(api::CACHE_BODY_MAX, 256 * 1024);
    let mut cache = api::Cache::default();
    cache.put(
        "big".into(),
        "\"e\"".into(),
        vec![0; api::CACHE_BODY_MAX + 1],
    );
    assert!(cache.get("big").is_none());
    cache.put("fits".into(), "\"e\"".into(), vec![0; api::CACHE_BODY_MAX]);
    assert!(cache.get("fits").is_some());
}

#[test]
fn a_304_after_an_eviction_in_the_same_batch_still_gets_its_body() {
    let fake = host();
    let body_of = |url: &str| {
        let name = url.rsplit('/').next().unwrap();
        let size = if name == "a" || name == "b" {
            200_000
        } else {
            250_000
        };
        vec![name.as_bytes()[0]; size]
    };
    on_api(&fake, move |request| {
        let mut response = if if_none_match(request).is_some() {
            status(304, "", Vec::new())?
        } else {
            ok(body_of(&request.url))?
        };
        response.headers.push(("etag".into(), "\"t\"".into()));
        Ok(response)
    });
    let get = |name: &str| api::get_request(&format!("/x/{name}"), "application/json").unwrap();
    // Cache: b (oldest), c, d, e: 950 000 bytes.
    let primed = api::send_all(vec![get("b"), get("c"), get("d"), get("e")]).unwrap();
    assert!(primed.iter().all(|r| r.as_ref().unwrap().status == 200));
    // a is new (200, 200 000 bytes: evicts b); b answers 304.
    let answers = api::send_all(vec![get("a"), get("b")]).unwrap();
    let b = answers[1].as_ref().unwrap();
    assert_eq!(b.status, 200);
    assert_eq!(b.body, vec![b'b'; 200_000]);
}

#[test]
fn files_and_checks_that_did_not_load_say_so_and_keep_the_rest() {
    for failure in [Error::Offline, Error::Failed("cancelled".into())] {
        let fake = host();
        on_api(&fake, move |request| {
            let path = path_of(request);
            if path.contains("/files?") || path.contains("/check-runs") {
                return Err(failure.clone());
            }
            api_ok(request)
        });
        let (panel, _) = open_panel(&fake);
        let tree = shown(&fake, &panel);
        assert_text(&tree, &strings::t("files-not-loaded"));
        assert_text(&tree, &strings::t("checks-not-loaded"));
        assert_no_text(&tree, &strings::t("no-checks"));
        assert!(has_diff(&tree), "the diff still shows");
        assert!(!has_skeleton(&tree));
        assert_text(&tree, PR_TITLE);
        view::validate(&tree).unwrap();
    }
}

#[test]
fn a_failed_refresh_keeps_the_shown_content_and_says_so() {
    let fake = host();
    on_api(&fake, api_ok);
    let (panel, _) = open_panel(&fake);
    let before = trees_for(&fake, &panel).len();
    on_api(&fake, |_| status(500, r#"{"message":"boom"}"#, Vec::new()));
    let steps_before = steps(&fake, &panel).len();
    click(&fake, &panel, "refresh-panel|northwind/parla|385").unwrap();
    assert_eq!(
        trees_for(&fake, &panel).len(),
        before,
        "the shown tree is left alone"
    );
    assert_eq!(steps(&fake, &panel)[steps_before..].last(), Some(&None));
    assert!(
        fake.toasts()
            .contains(&(strings::t("refresh-failed"), ToastKind::Error))
    );
}

#[test]
fn a_new_token_clears_the_cache() {
    let fake = host();
    let calls = on_api(&fake, etag_api);
    open_panel(&fake);
    crate::login::save_token("another-token").unwrap();
    let first = calls.borrow().len();
    open_panel(&fake);
    assert!(
        calls.borrow()[first..]
            .iter()
            .all(|r| if_none_match(r).is_none()),
        "nothing from the old account is reused"
    );
}

// ---- PR redesign API calls (commits, timeline, checks, merge, viewed files)

fn body_json(request: &Request) -> serde_json::Value {
    serde_json::from_slice(request.body.as_deref().expect("a request body")).unwrap()
}

fn has_header(request: &Request, name: &str, value: &str) -> bool {
    request.headers.iter().any(|(n, v)| n == name && v == value)
}

#[test]
fn pr_commits_parse_and_only_the_head_carries_a_status() {
    let _fake = host();
    let calls = on_api(&_fake, |request| {
        let path = path_of(request);
        if path == "/repos/northwind/parla/pulls/385/commits?per_page=100" {
            return ok(r#"[
                {"sha":"aaa111","commit":{"message":"first line\n\nbody","author":{"name":"Marta","date":"2026-11-27T10:00:00Z"}},"author":{"login":"mvidal"}},
                {"sha":"bbb222","commit":{"message":"second","author":{"name":"Joan","date":"2026-11-28T09:00:00Z"}},"author":null}
            ]"#);
        }
        if path.ends_with("/commits/bbb222/check-runs?per_page=100") {
            return ok(
                r#"{"check_runs":[{"name":"build","status":"completed","conclusion":"failure"}]}"#,
            );
        }
        if path.ends_with("/commits/bbb222/status") {
            return ok(r#"{"statuses":[]}"#);
        }
        panic!("unexpected {path}");
    });
    let commits = api::pr_commits(&repo(), "385").unwrap();
    assert_eq!(commits.len(), 2);
    assert_eq!(commits[0].sha, "aaa111");
    assert_eq!(commits[0].message_head, "first line");
    assert_eq!(commits[0].author, "mvidal");
    assert_eq!(commits[0].date, "2026-11-27T10:00:00Z");
    assert_eq!(commits[0].status, None);
    assert_eq!(commits[1].author, "Joan");
    assert_eq!(commits[1].status, Some(cards::CheckState::Failed));
    assert!(
        calls
            .borrow()
            .iter()
            .all(|r| has_header(r, "x-github-api-version", "2022-11-28"))
    );
}

#[test]
fn review_comments_parse_with_outdated_lines() {
    let fake = host();
    let calls = on_api(&fake, |_| {
        ok(r#"[
            {"path":"src/a.rs","line":12,"side":"RIGHT","user":{"login":"mvidal"},"body":"nit","created_at":"2026-11-28T09:00:00Z"},
            {"path":"src/b.rs","line":null,"side":"LEFT","user":null,"body":"old","created_at":"2026-11-28T09:01:00Z"}
        ]"#)
    });
    let list = api::review_comments(&repo(), "385").unwrap();
    assert_eq!(
        paths(&calls),
        ["/repos/northwind/parla/pulls/385/comments?per_page=100"]
    );
    assert_eq!(list[0].path, "src/a.rs");
    assert_eq!(list[0].line, Some(12));
    assert_eq!(list[0].side, "RIGHT");
    assert_eq!(list[0].author, "mvidal");
    assert_eq!(list[0].body, "nit");
    assert_eq!(list[1].line, None);
    assert_eq!(list[1].author, "");
}

#[test]
fn timeline_keeps_only_the_wanted_kinds() {
    let fake = host();
    let calls = on_api(&fake, |_| {
        ok(r#"[
            {"event":"commented","user":{"login":"mvidal"},"body":"hi","created_at":"2026-11-28T09:00:00Z"},
            {"event":"reviewed","user":{"login":"jroca"},"state":"approved","body":"ok","submitted_at":"2026-11-28T09:01:00Z"},
            {"event":"committed","sha":"abc","message":"fix\n\nmore","author":{"name":"Marta","date":"2026-11-28T09:02:00Z"}},
            {"event":"labeled","actor":{"login":"mvidal"},"label":{"name":"bug"},"created_at":"2026-11-28T09:03:00Z"},
            {"event":"review_requested","actor":{"login":"mvidal"},"requested_reviewer":{"login":"jroca"},"created_at":"2026-11-28T09:04:00Z"},
            {"event":"merged","actor":{"login":"mvidal"},"created_at":"2026-11-28T09:05:00Z"},
            {"event":"closed","actor":{"login":"mvidal"},"created_at":"2026-11-28T09:06:00Z"},
            {"event":"reopened","actor":{"login":"mvidal"},"created_at":"2026-11-28T09:07:00Z"},
            {"event":"subscribed","actor":{"login":"mvidal"},"created_at":"2026-11-28T09:08:00Z"},
            {"event":"mentioned","actor":{"login":"mvidal"},"created_at":"2026-11-28T09:09:00Z"}
        ]"#)
    });
    let items = api::timeline(&repo(), "385").unwrap();
    assert_eq!(
        paths(&calls),
        ["/repos/northwind/parla/issues/385/timeline?per_page=100"]
    );
    let kinds: Vec<&str> = items.iter().map(|i| i.kind.as_str()).collect();
    assert_eq!(
        kinds,
        [
            "commented",
            "reviewed",
            "committed",
            "labeled",
            "review_requested",
            "merged",
            "closed",
            "reopened"
        ]
    );
    assert_eq!(items[0].author, "mvidal");
    assert_eq!(items[0].text, "hi");
    assert_eq!(items[1].text, "ok");
    assert_eq!(items[1].detail, "approved");
    assert_eq!(items[2].author, "Marta");
    assert_eq!(items[2].detail, "abc");
    assert_eq!(items[2].text, "fix");
    assert_eq!(items[3].detail, "bug");
    assert_eq!(items[4].detail, "jroca");
    assert_eq!(items[5].created, "2026-11-28T09:05:00Z");
}

#[test]
fn jobs_parse_steps() {
    let fake = host();
    let calls = on_api(&fake, |_| {
        ok(
            r#"{"total_count":1,"jobs":[{"id":88,"name":"test","status":"completed","conclusion":"failure",
            "steps":[{"name":"Set up","conclusion":"success","number":1},{"name":"Run tests","conclusion":"failure","number":2}]}]}"#,
        )
    });
    let jobs = api::jobs(&repo(), 7700002048).unwrap();
    assert_eq!(
        paths(&calls),
        ["/repos/northwind/parla/actions/runs/7700002048/jobs?per_page=100"]
    );
    assert_eq!(jobs[0].id, 88);
    assert_eq!(jobs[0].name, "test");
    assert_eq!(jobs[0].conclusion, "failure");
    assert_eq!(jobs[0].steps.len(), 2);
    assert_eq!(jobs[0].steps[1].name, "Run tests");
    assert_eq!(jobs[0].steps[1].conclusion, "failure");
    assert_eq!(jobs[0].steps[1].number, 2);
}

#[test]
fn annotations_parse() {
    let fake = host();
    let calls = on_api(&fake, |_| {
        ok(r#"[{"path":"src/a.rs","start_line":7,"annotation_level":"failure","message":"boom"}]"#)
    });
    let list = api::annotations(&repo(), 555).unwrap();
    assert_eq!(
        paths(&calls),
        ["/repos/northwind/parla/check-runs/555/annotations?per_page=100"]
    );
    assert_eq!(list[0].path, "src/a.rs");
    assert_eq!(list[0].line, 7);
    assert_eq!(list[0].level, "failure");
    assert_eq!(list[0].message, "boom");
}

fn graphql_ok(request: &Request) -> Result<Response, Error> {
    assert_eq!(request.method, Method::Post);
    assert_eq!(request.url, "https://api.github.com/graphql");
    ok(viewer_data(false, true, true, "WRITE", false))
}

/// The viewed-files query's answer: who the viewer is to the pull request,
/// and no viewed files.
fn viewer_data(
    author: bool,
    can_close: bool,
    can_reopen: bool,
    permission: &str,
    archived: bool,
) -> String {
    serde_json::json!({ "data": { "node": {
        "viewerDidAuthor": author,
        "viewerCanClose": can_close,
        "viewerCanReopen": can_reopen,
        "repository": { "viewerPermission": permission, "isArchived": archived },
        "files": { "nodes": [] },
    }}})
    .to_string()
}

#[test]
fn viewed_files_reads_the_graphql_node() {
    let fake = host();
    let calls = on_api(&fake, |request| {
        assert_eq!(request.url, "https://api.github.com/graphql");
        ok(r#"{"data":{"node":{"files":{"nodes":[
            {"path":"a.rs","viewerViewedState":"VIEWED"},
            {"path":"b.rs","viewerViewedState":"UNVIEWED"},
            {"path":"c.rs","viewerViewedState":"DISMISSED"}]}}}}"#)
    });
    let (map, _) = api::viewed_files("PR_node1").unwrap();
    assert_eq!(map.len(), 3);
    assert!(map["a.rs"]);
    assert!(!map["b.rs"]);
    assert!(!map["c.rs"]);
    let body = body_json(&calls.borrow()[0]);
    assert_eq!(body["variables"]["id"], "PR_node1");
    let query = body["query"].as_str().unwrap();
    assert!(query.contains("files(first:100)"), "{query}");
    assert!(query.contains("viewerViewedState"), "{query}");
}

#[test]
fn merge_puts_the_sha_and_method() {
    let fake = host();
    let calls = on_api(&fake, |_| ok(r#"{"merged":true}"#));
    api::merge(&repo(), "385", "abc123").unwrap();
    let request = calls.borrow()[0].clone();
    assert_eq!(request.method, Method::Put);
    assert_eq!(path_of(&request), "/repos/northwind/parla/pulls/385/merge");
    assert_eq!(
        body_json(&request),
        serde_json::json!({"sha":"abc123","merge_method":"merge"})
    );
}

#[test]
fn merge_405_maps_to_refused_with_message() {
    let fake = host();
    on_api(&fake, |_| {
        status(
            405,
            r#"{"message":"Required status check \"build\" is expected."}"#,
            Vec::new(),
        )
    });
    assert_eq!(
        api::merge(&repo(), "385", "abc123"),
        Err(Failure::Refused(
            "Required status check \"build\" is expected.".into()
        ))
    );
}

#[test]
fn close_patches_the_state() {
    let fake = host();
    let calls = on_api(&fake, |_| ok("{}"));
    api::close(&repo(), "385").unwrap();
    let request = calls.borrow()[0].clone();
    assert_eq!(request.method, Method::Patch);
    assert_eq!(path_of(&request), "/repos/northwind/parla/pulls/385");
    assert_eq!(body_json(&request), serde_json::json!({"state":"closed"}));
}

#[test]
fn reruns_post_to_the_actions_endpoints() {
    let fake = host();
    let calls = on_api(&fake, |_| status(201, "{}", Vec::new()));
    api::rerun_failed(&repo(), 7700002048).unwrap();
    api::rerun_job(&repo(), 8800002).unwrap();
    let calls = calls.borrow();
    assert!(calls.iter().all(|r| r.method == Method::Post));
    assert_eq!(
        path_of(&calls[0]),
        "/repos/northwind/parla/actions/runs/7700002048/rerun-failed-jobs"
    );
    assert_eq!(
        path_of(&calls[1]),
        "/repos/northwind/parla/actions/jobs/8800002/rerun"
    );
}

#[test]
fn convert_to_draft_sends_the_mutation() {
    let fake = host();
    let calls = on_api(&fake, graphql_ok);
    api::convert_to_draft("PR_node1").unwrap();
    let body = body_json(&calls.borrow()[0]);
    assert!(
        body["query"]
            .as_str()
            .unwrap()
            .contains("convertPullRequestToDraft")
    );
    assert_eq!(body["variables"]["id"], "PR_node1");
}

#[test]
fn set_viewed_marks_and_unmarks() {
    let fake = host();
    let calls = on_api(&fake, graphql_ok);
    api::set_viewed("PR_node1", "src/a.rs", true).unwrap();
    api::set_viewed("PR_node1", "src/a.rs", false).unwrap();
    let calls = calls.borrow();
    let (on, off) = (body_json(&calls[0]), body_json(&calls[1]));
    assert!(on["query"].as_str().unwrap().contains("markFileAsViewed"));
    assert!(
        off["query"]
            .as_str()
            .unwrap()
            .contains("unmarkFileAsViewed")
    );
    for body in [&on, &off] {
        assert_eq!(body["variables"]["id"], "PR_node1");
        assert_eq!(body["variables"]["path"], "src/a.rs");
    }
}

#[test]
fn graphql_errors_map_to_failure() {
    let fake = host();
    let respond = |kind: &'static str| {
        move |_: &Request| {
            ok(format!(
                r#"{{"data":null,"errors":[{{"type":"{kind}","message":"nope"}}]}}"#
            ))
        }
    };
    on_api(&fake, respond("FORBIDDEN"));
    assert_eq!(
        api::convert_to_draft("PR_node1"),
        Err(Failure::Refused("nope".into()))
    );
    on_api(&fake, respond("NOT_FOUND"));
    assert_eq!(api::viewed_files("PR_node1"), Err(Failure::NotFound));
    on_api(&fake, respond("SOMETHING_ELSE"));
    assert_eq!(
        api::set_viewed("PR_node1", "a", true),
        Err(Failure::Refused("nope".into()))
    );
}

#[test]
fn manifest_declares_windows_and_storage() {
    let manifest: toml::Value = toml::from_str(MANIFEST).unwrap();
    let caps = &manifest["capabilities"];
    assert_eq!(caps["windows"].as_bool(), Some(true));
    assert_eq!(caps["storage"].as_bool(), Some(true));
    let hosts = caps["network"].as_array().unwrap();
    assert!(hosts.iter().any(|h| h.as_str() == Some("api.github.com")));
}

// The pull request window.

/// The window `open-window` makes for the fixture pull request, with `edit`
/// applied to the REST answer first.
fn open_window_with(
    fake: &FakeHost,
    edit: impl Fn(&mut serde_json::Value) + 'static,
) -> (Calls, String, ViewTree) {
    let calls = on_api(fake, move |request| {
        let path = path_of(request);
        let is_pr = path == "/repos/northwind/parla/pulls/385" && !accepts_diff(request);
        if is_pr && request.method == Method::Get {
            let mut pr: serde_json::Value = serde_json::from_str(PR_PANEL).unwrap();
            edit(&mut pr);
            return ok(pr.to_string());
        }
        if request.method == Method::Put && path.ends_with("/merge") {
            return ok("{}");
        }
        api_ok(request)
    });
    click(fake, VIEW, "open-window|northwind/parla|385").unwrap();
    let (view, tree) = opened_window(fake);
    (calls, view, tree)
}

fn opened_window(fake: &FakeHost) -> (String, ViewTree) {
    fake.ui_calls()
        .iter()
        .rev()
        .find_map(|call| match call {
            UiCall::OpenWindow { view, tree, .. } => Some((view.clone(), tree.clone())),
            _ => None,
        })
        .expect("no window was opened")
}

fn window_data(fake: &FakeHost) -> panel::PanelData {
    on_api(fake, api_ok);
    load_data(&repo(), "385").unwrap()
}

fn window_of(data: &panel::PanelData, tab: window::WindowTab, split: bool) -> ViewTree {
    let state = window::WindowState {
        diff_split: split,
        ..window::WindowState::default()
    };
    window::build(data, &repo(), "385", tab, &state)
}

fn tree_entries(tree: &ViewTree) -> &[view::TreeEntry] {
    tree.nodes
        .iter()
        .find_map(|node| match &node.kind {
            NodeKind::Tree(block) => Some(block.entries.as_slice()),
            _ => None,
        })
        .expect("a tree")
}

fn window_writes(calls: &Calls) -> usize {
    calls
        .borrow()
        .iter()
        .filter(|r| r.method != Method::Get && path_of(r) != "/graphql")
        .count()
}

const TABS: [window::WindowTab; 4] = [
    window::WindowTab::Conversation,
    window::WindowTab::Commits,
    window::WindowTab::Checks,
    window::WindowTab::Files,
];

#[test]
fn window_header_same_on_every_tab() {
    let fake = host();
    let data = window_data(&fake);
    let first = window_of(&data, TABS[0], false).header.expect("a header");
    for tab in TABS {
        let tree = window_of(&data, tab, false);
        view::validate(&tree).unwrap();
        let header = tree.header.expect("a header");
        assert_eq!(format!("{header:?}"), format!("{first:?}"));
    }
    let actions: Vec<(&str, bool)> = first
        .actions
        .iter()
        .map(|a| (a.id.as_str(), a.icon_only))
        .collect();
    assert_eq!(
        actions,
        [
            (format!("copy-link|{PR_URL}").as_str(), true),
            (format!("open-browser|{PR_URL}").as_str(), true),
            ("back-to-panel|northwind/parla|385", true),
            ("request-changes|northwind/parla|385", false),
            ("approve|northwind/parla|385", false),
        ]
    );
    assert_eq!(first.actions[4].look, view::ButtonLook::Primary);
    let menu: Vec<&str> = first.menu.iter().map(|m| m.id.as_str()).collect();
    assert_eq!(
        menu,
        [
            "menu|northwind/parla|385|merge",
            "menu|northwind/parla|385|draft",
            "menu|northwind/parla|385|copy-branch",
            "menu|northwind/parla|385|close",
        ]
    );
    assert!(first.menu[3].danger && first.menu[3].separator_before);
}

#[test]
fn window_diff_toggle_only_on_the_files_tab() {
    let fake = host();
    let data = window_data(&fake);
    for tab in TABS {
        let tree = window_of(&data, tab, false);
        view::validate(&tree).unwrap();
        let toggles = tree
            .nodes
            .iter()
            .filter(|n| matches!(n.kind, NodeKind::Segmented(_)))
            .count();
        let expected = usize::from(tab == window::WindowTab::Files);
        assert_eq!(toggles, expected, "{tab:?}");
    }
}

#[test]
fn window_diff_toggle_leaves_before_the_next_tab_loads() {
    let fake = Rc::new(host());
    // Failed checks have a job, so the Checks tab has something to read.
    on_api(&fake, failed_checks_api);
    click(&fake, VIEW, "open-window|northwind/parla|385").unwrap();
    let (window, _) = opened_window(&fake);
    let toggles = |tree: &ViewTree| {
        tree.nodes
            .iter()
            .filter(|n| matches!(n.kind, NodeKind::Segmented(_)))
            .count()
    };
    // What the window shows while each read of a first load is in flight.
    let shown: Rc<RefCell<Vec<usize>>> = Rc::default();
    let (probe, seen, view) = (Rc::downgrade(&fake), shown.clone(), window.clone());
    on_api(&fake, move |request| {
        let fake = probe.upgrade().expect("the host");
        let tree = fake.view_tree(&view).expect("a tree");
        seen.borrow_mut().push(toggles(&tree));
        failed_checks_api(request)
    });
    let pick = |index| {
        fake.set_invocation(Invocation::UserAction);
        GithubPreviewer::view_event(
            window.clone(),
            Event::Tab(IndexEvent {
                node: "tab|northwind/parla|385".into(),
                index,
            }),
        )
        .unwrap();
    };
    // Commits, then Checks, each straight from Files.
    for tab in [1, 2] {
        pick(3);
        assert_eq!(toggles(&fake.view_tree(&window).unwrap()), 1);
        shown.borrow_mut().clear();
        pick(tab);
        let shown = shown.borrow();
        assert!(!shown.is_empty(), "tab {tab} read nothing");
        assert!(shown.iter().all(|n| *n == 0), "tab {tab}: {shown:?}");
    }
}

#[test]
fn merge_disabled_when_blocked() {
    let fake = host();
    let mut data = window_data(&fake);
    data.pr["mergeable_state"] = "blocked".into();
    let header = window_of(&data, window::WindowTab::Files, false)
        .header
        .unwrap();
    assert!(header.menu[0].disabled);
    assert_eq!(header.menu[0].note.as_deref(), Some("Not ready to merge"));
    data.pr["mergeable_state"] = "clean".into();
    let header = window_of(&data, window::WindowTab::Files, false)
        .header
        .unwrap();
    assert!(!header.menu[0].disabled);
}

#[test]
fn merge_hidden_when_draft() {
    let fake = host();
    let mut data = window_data(&fake);
    data.pr["mergeable_state"] = "clean".into();
    data.pr["isDraft"] = true.into();
    let tree = window_of(&data, window::WindowTab::Conversation, false);
    let header = tree.header.as_ref().unwrap();
    assert!(header.menu.iter().all(|m| !m.id.ends_with("|merge")));
    assert!(
        buttons(&tree)
            .iter()
            .all(|(id, _)| !id.starts_with("banner-merge"))
    );
}

#[test]
fn menu_close_asks_to_confirm() {
    let fake = host();
    let (calls, window, _) = open_window_with(&fake, |_| {});
    let before = calls.borrow().len();
    click(&fake, &window, "menu|northwind/parla|385|close").unwrap();
    assert_eq!(window_writes(&calls), 0);
    assert_eq!(calls.borrow().len(), before, "the click called the API");
    let tree = fake.view_tree(&window).unwrap();
    assert!(
        callouts(&tree).iter().any(
            |(tone, text)| *tone == Tone::Danger && text.starts_with("Closes the pull request")
        )
    );
    click(&fake, &window, "menu-cancel").unwrap();
    assert!(
        callouts(&fake.view_tree(&window).unwrap())
            .iter()
            .all(|(_, text)| !text.starts_with("Closes the pull request"))
    );
}

#[test]
fn confirm_merge_calls_put() {
    let fake = host();
    let (calls, window, _) = open_window_with(&fake, |pr| {
        pr["mergeable_state"] = "clean".into();
    });
    click(&fake, &window, "menu|northwind/parla|385|merge").unwrap();
    assert_eq!(window_writes(&calls), 0);
    click(&fake, &window, "menu-confirm|northwind/parla|385|merge").unwrap();
    let puts: Vec<String> = calls
        .borrow()
        .iter()
        .filter(|r| r.method == Method::Put)
        .map(|r| path_of(r).to_owned())
        .collect();
    assert_eq!(puts, ["/repos/northwind/parla/pulls/385/merge"]);
    assert!(
        fake.toasts()
            .contains(&("Pull request merged".to_string(), ToastKind::Success))
    );
}

#[test]
fn back_to_panel_opens_panel_then_closes_window() {
    let fake = host();
    let (_, window, _) = open_window_with(&fake, |_| {});
    click(&fake, &window, "back-to-panel|northwind/parla|385").unwrap();
    let calls = fake.ui_calls();
    let opened = calls
        .iter()
        .position(|c| matches!(c, UiCall::OpenPanel { .. }))
        .expect("the panel was opened");
    let closed = calls
        .iter()
        .position(|c| matches!(c, UiCall::Close { view } if *view == window))
        .expect("the window was closed");
    assert!(opened < closed);
}

#[test]
fn diff_mode_persists() {
    let fake = host();
    let (_, window, tree) = open_window_with(&fake, |_| {});
    assert!(tree.nodes.iter().all(|n| match &n.kind {
        NodeKind::Diff(d) => !d.split,
        _ => true,
    }));
    // The control is on the Files tab only.
    GithubPreviewer::view_event(
        window.clone(),
        Event::Tab(IndexEvent {
            node: "tab|northwind/parla|385".into(),
            index: 3,
        }),
    )
    .unwrap();
    fake.set_invocation(Invocation::UserAction);
    GithubPreviewer::view_event(
        window.clone(),
        Event::Change(view::ChangeEvent {
            node: "diff-mode".into(),
            value: FieldValue::Choice("split".into()),
        }),
    )
    .unwrap();
    assert_eq!(
        fake.storage_value(
            &parla_client_plugin_sdk::host::storage::Scope::Global,
            "diff-mode"
        ),
        Some(b"split".to_vec())
    );
    let tree = fake.view_tree(&window).unwrap();
    let diffs: Vec<bool> = tree
        .nodes
        .iter()
        .filter_map(|n| match &n.kind {
            NodeKind::Diff(d) => Some(d.split),
            _ => None,
        })
        .collect();
    assert!(!diffs.is_empty() && diffs.iter().all(|s| *s));
    let segmented = tree.nodes.iter().find_map(|n| match &n.kind {
        NodeKind::Segmented(s) => Some(s.value.clone()),
        _ => None,
    });
    assert_eq!(segmented, Some(Some("split".to_string())));
}

#[test]
fn viewed_check_calls_graphql_and_updates_tree() {
    let fake = host();
    let (calls, window, tree) = open_window_with(&fake, |pr| pr["node_id"] = "PR_node1".into());
    assert_eq!(tree_entries(&tree)[0].checked, Some(false));
    let path = tree_entries(&tree)[0].label.clone();
    fake.set_invocation(Invocation::UserAction);
    GithubPreviewer::view_event(
        window.clone(),
        Event::Check(view::CheckEvent {
            node: "files-tree".into(),
            index: 0,
            checked: true,
        }),
    )
    .unwrap();
    let body = calls
        .borrow()
        .iter()
        .filter(|r| path_of(r) == "/graphql")
        .map(body_of)
        .next_back()
        .expect("a graphql call");
    assert!(body["query"].as_str().unwrap().contains("markFileAsViewed"));
    assert_eq!(body["variables"]["path"], path);
    let tree = fake.view_tree(&window).unwrap();
    assert_eq!(tree_entries(&tree)[0].checked, Some(true));
}

#[test]
fn same_pr_reuses_window() {
    let fake = host();
    let (_, window, _) = open_window_with(&fake, |_| {});
    click(&fake, VIEW, "open-window|northwind/parla|385").unwrap();
    click(&fake, &window, "open-window|northwind/parla|385").unwrap();
    let opens = fake
        .ui_calls()
        .iter()
        .filter(|call| matches!(call, UiCall::OpenWindow { .. }))
        .count();
    assert_eq!(opens, 1);
}

#[test]
fn window_tree_validates_large_pr() {
    let fake = host();
    let mut data = window_data(&fake);
    let mut diff = String::new();
    for i in 0..300 {
        diff.push_str(&format!(
            "diff --git a/d{}/f{i}.rs b/d{}/f{i}.rs\n--- a/d{}/f{i}.rs\n+++ b/d{}/f{i}.rs\n@@ -1,1 +1,3 @@\n keep\n+added {i}\n+more {i}\n",
            i % 7, i % 7, i % 7, i % 7
        ));
    }
    data.diff = Some(panel::parse_diff(&diff));
    data.pr["changedFiles"] = 350.into();
    for tab in TABS {
        let tree = window_of(&data, tab, true);
        view::validate(&tree).unwrap();
    }
    let tree = window_of(&data, window::WindowTab::Files, true);
    assert_eq!(tree_entries(&tree).len(), 300);
    assert_text(
        &tree,
        "Showing the first 300 of 350 files. Open the pull request in the browser to see the rest.",
    );
}

// ---- Conversation, Commits and Checks tabs

fn tab_event(fake: &FakeHost, view: &str, index: u32) {
    fake.set_invocation(Invocation::UserAction);
    GithubPreviewer::view_event(
        view.into(),
        Event::Tab(IndexEvent {
            node: "tab|northwind/parla|385".into(),
            index,
        }),
    )
    .unwrap();
}

/// The fixture API with a pull request whose checks `test` and `lint` failed.
fn failed_checks_api(request: &Request) -> Result<Response, Error> {
    let path = path_of(request);
    if request.method == Method::Post && path.contains("/actions/jobs/") {
        return ok("{}");
    }
    if path.ends_with("/check-runs?per_page=100") {
        return ok(PR_CHECKS_FAILED);
    }
    if path.contains("/actions/runs/7700002048/jobs") {
        return ok(JOBS_FAILED);
    }
    if path.contains("/check-runs/8800002/annotations") {
        return ok(ANNOTATIONS);
    }
    if path.contains("/annotations") {
        return ok("[]");
    }
    api_ok(request)
}

fn button_rows(tree: &ViewTree) -> Vec<(String, String, bool)> {
    tree.nodes
        .iter()
        .filter_map(|n| match &n.kind {
            NodeKind::Button(b) => Some((
                n.id.clone().unwrap_or_default(),
                b.label.clone(),
                b.disabled,
            )),
            _ => None,
        })
        .collect()
}

#[test]
fn commits_grouped_by_day() {
    let fake = host();
    let data = window_data(&fake);
    let commit = |sha: &str, head: &str, date: &str| api::Commit {
        sha: sha.into(),
        message_head: head.into(),
        author: "atanaka".into(),
        date: date.into(),
        status: None,
    };
    let state = window::WindowState {
        commits: Some(vec![
            commit("a41e9b2d0a1f", "Rename Paper", "2026-11-27T23:30:00-02:00"),
            commit("b51e9b2d0a1f", "Darken ring", "2026-11-28T08:20:00Z"),
            commit("c61e9b2d0a1f", "Update docs", "2026-11-28T08:40:00Z"),
        ]),
        ..window::WindowState::default()
    };
    let tree = window::build(&data, &repo(), "385", window::WindowTab::Commits, &state);
    view::validate(&tree).unwrap();
    let all = texts(&tree);
    let at = |needle: &str| {
        all.iter()
            .position(|t| t == needle)
            .unwrap_or_else(|| panic!("no `{needle}` in {all:#?}"))
    };
    // 23:30 at -02:00 is the 28th in UTC: one day group holds all three.
    let day = "2026-11-28";
    assert_eq!(all.iter().filter(|t| *t == day).count(), 1, "{all:#?}");
    assert!(at(day) < at("Rename Paper") && at("Rename Paper") < at("Darken ring"));
    assert!(at("Darken ring") < at("Update docs"));
    assert_text(&tree, "a41e9b2");
    let copies: Vec<String> = button_rows(&tree)
        .into_iter()
        .map(|(id, ..)| id)
        .filter(|id| id.starts_with("copy-sha|"))
        .collect();
    assert_eq!(
        copies,
        [
            "copy-sha|a41e9b2d0a1f",
            "copy-sha|b51e9b2d0a1f",
            "copy-sha|c61e9b2d0a1f"
        ]
    );
    // Two days make two headings, oldest first.
    let state = window::WindowState {
        commits: Some(vec![
            commit("a41e9b2d0a1f", "Rename Paper", "2026-11-27T10:00:00Z"),
            commit("b51e9b2d0a1f", "Darken ring", "2026-11-28T08:20:00Z"),
        ]),
        ..window::WindowState::default()
    };
    let tree = window::build(&data, &repo(), "385", window::WindowTab::Commits, &state);
    let all = texts(&tree);
    let first = all.iter().position(|t| t == "2026-11-27").expect("day 27");
    let second = all.iter().position(|t| t == "2026-11-28").expect("day 28");
    assert!(first < second);
}

#[test]
fn copy_sha_copies() {
    let fake = host();
    let (_, window, _) = open_window_with(&fake, |_| {});
    click(
        &fake,
        &window,
        "copy-sha|a41e9b2d0a1f4e3b8c7d6a5f4e3d2c1b0a998877",
    )
    .unwrap();
    assert!(fake.ui_calls().iter().any(|c| matches!(c,
        UiCall::Copy { text } if text == "a41e9b2d0a1f4e3b8c7d6a5f4e3d2c1b0a998877")));
    // Anything that is not a sha is ignored.
    let before = fake.ui_calls().len();
    click(&fake, &window, "copy-sha|not a sha").unwrap();
    assert_eq!(fake.ui_calls().len(), before);
}

#[test]
fn tabs_load_when_first_shown() {
    let fake = host();
    let (calls, window, tree) = open_window_with(&fake, |_| {});
    // The Conversation tab is the first shown: its timeline is read at once.
    assert!(paths(&calls).iter().any(|p| p.contains("/timeline")));
    assert!(
        !paths(&calls)
            .iter()
            .any(|p| p.contains("/pulls/385/commits"))
    );
    assert_text(&fake.view_tree(&window).unwrap(), "Looks good so far.");
    drop(tree);
    tab_event(&fake, &window, 1);
    let commits = |calls: &Calls| {
        paths(calls)
            .iter()
            .filter(|p| p.contains("/pulls/385/commits"))
            .count()
    };
    assert_eq!(commits(&calls), 1);
    assert_text(&fake.view_tree(&window).unwrap(), "Darken the focus ring");
    tab_event(&fake, &window, 0);
    tab_event(&fake, &window, 1);
    assert_eq!(commits(&calls), 1, "a shown tab was loaded again");
}

#[test]
fn checks_selects_first_failed() {
    let fake = host();
    on_api(&fake, failed_checks_api);
    let data = load_data(&repo(), "385").unwrap();
    let items = window::checks::items(&data.pr);
    assert_eq!(items.len(), 3);
    let state = window::WindowState::default();
    assert_eq!(window::checks::selected(&state, &items), Some(1));
    // A pick of the user wins.
    let state = window::WindowState {
        selected_check: Some(2),
        ..window::WindowState::default()
    };
    assert_eq!(window::checks::selected(&state, &items), Some(2));

    let (calls, window, _) = {
        let calls = on_api(&fake, failed_checks_api);
        click(&fake, VIEW, "open-window|northwind/parla|385").unwrap();
        let (view, tree) = opened_window(&fake);
        (calls, view, tree)
    };
    tab_event(&fake, &window, 2);
    // The failed job's steps and annotations were read, the passed one's not.
    let seen = paths(&calls);
    assert!(
        seen.iter()
            .any(|p| p.contains("/actions/runs/7700002048/jobs")),
        "{seen:#?}"
    );
    assert!(
        seen.iter()
            .any(|p| p.contains("/check-runs/8800002/annotations"))
    );
    assert!(!seen.iter().any(|p| p.contains("/check-runs/8800001/")));
    let tree = fake.view_tree(&window).unwrap();
    view::validate(&tree).unwrap();
    assert_text(&tree, "Run cargo test");
    assert!(
        texts(&tree)
            .iter()
            .any(|t| t.contains("crates/themes/src/theme.rs:42") && t.contains("assertion failed"))
    );
    // Tabs show the failed count.
    assert!(texts(&tree).iter().any(|t| t == "Checks 2"));
    // Picking the other failed check reads its job.
    fake.set_invocation(Invocation::UserAction);
    GithubPreviewer::view_event(
        window.clone(),
        Event::Select(IndexEvent {
            node: "checks-list".into(),
            index: 2,
        }),
    )
    .unwrap();
    assert!(
        paths(&calls)
            .iter()
            .any(|p| p.contains("/check-runs/8800003/annotations"))
    );
    let rerun = button_rows(&fake.view_tree(&window).unwrap())
        .into_iter()
        .any(|(id, ..)| id == "rerun-job|northwind/parla|385|8800003");
    assert!(rerun);
}

#[test]
fn rerun_job_confirms_then_posts() {
    let fake = host();
    let calls = on_api(&fake, failed_checks_api);
    click(&fake, VIEW, "open-window|northwind/parla|385").unwrap();
    let (window, _) = opened_window(&fake);
    tab_event(&fake, &window, 2);
    assert!(
        button_rows(&fake.view_tree(&window).unwrap())
            .iter()
            .any(
                |(id, label, disabled)| id == "rerun-job|northwind/parla|385|8800002"
                    && label == "Re-run job"
                    && !disabled
            )
    );
    click(&fake, &window, "rerun-job|northwind/parla|385|8800002").unwrap();
    assert_eq!(window_writes(&calls), 0, "the click wrote before asking");
    assert!(
        callouts(&fake.view_tree(&window).unwrap())
            .iter()
            .any(|(tone, text)| *tone == Tone::Warning && text == "Starts this job again.")
    );
    click(&fake, &window, "menu-cancel").unwrap();
    assert_eq!(window_writes(&calls), 0);
    click(&fake, &window, "rerun-job|northwind/parla|385|8800002").unwrap();
    click(
        &fake,
        &window,
        "rerun-job-confirm|northwind/parla|385|8800002",
    )
    .unwrap();
    let posts: Vec<String> = calls
        .borrow()
        .iter()
        .filter(|r| r.method == Method::Post && path_of(r) != "/graphql")
        .map(|r| path_of(r).to_owned())
        .collect();
    assert_eq!(posts, ["/repos/northwind/parla/actions/jobs/8800002/rerun"]);
    assert!(
        fake.toasts()
            .contains(&("Job started again".to_string(), ToastKind::Success))
    );
}

#[test]
fn conversation_shows_merge_blocked_banner() {
    let fake = host();
    let mut data = window_data(&fake);
    data.pr["mergeable_state"] = "blocked".into();
    let state = window::WindowState {
        timeline: Some(Vec::new()),
        ..window::WindowState::default()
    };
    let tree = window::build(
        &data,
        &repo(),
        "385",
        window::WindowTab::Conversation,
        &state,
    );
    view::validate(&tree).unwrap();
    let banner = callouts(&tree)
        .into_iter()
        .find(|(tone, _)| *tone == Tone::Warning)
        .expect("a warning banner");
    assert_eq!(banner.1, "Not ready to merge");
    let merge = button_rows(&tree)
        .into_iter()
        .find(|(id, ..)| id == "banner-merge|northwind/parla|385")
        .expect("a Merge button");
    assert!(merge.2, "Merge is enabled");
    // The side holds Reviewers, Labels and Milestone.
    assert_text(&tree, "Reviewers");
    assert_text(&tree, "Labels");
    assert_text(&tree, "Milestone");
    assert_text(&tree, "atanaka");
    assert!(texts(&tree).iter().any(|t| t.contains("themes")));
    // A draft says so.
    data.pr["isDraft"] = true.into();
    let tree = window::build(
        &data,
        &repo(),
        "385",
        window::WindowTab::Conversation,
        &state,
    );
    assert!(
        callouts(&tree)
            .iter()
            .any(|(_, t)| t == "A draft cannot be merged")
    );
    // A clean pull request has no banner.
    data.pr["isDraft"] = false.into();
    data.pr["mergeable_state"] = "clean".into();
    let tree = window::build(
        &data,
        &repo(),
        "385",
        window::WindowTab::Conversation,
        &state,
    );
    assert!(
        callouts(&tree)
            .iter()
            .all(|(tone, _)| *tone != Tone::Warning)
    );
    assert!(
        !button_rows(&tree)
            .iter()
            .any(|(id, ..)| id.ends_with("|merge"))
    );
}

#[test]
fn conversation_timeline_shows_reviews_commits_and_unmapped_comments() {
    let fake = host();
    let data = window_data(&fake);
    let items = api::timeline(&repo(), "385").unwrap();
    let state = window::WindowState {
        timeline: Some(items),
        ..window::WindowState::default()
    };
    let tree = window::build(
        &data,
        &repo(),
        "385",
        window::WindowTab::Conversation,
        &state,
    );
    assert_text(&tree, "Changes requested");
    assert_text(&tree, "Please update the docs first.");
    assert_text(&tree, "Looks good so far.");
    assert!(
        texts(&tree)
            .iter()
            .any(|t| t.contains("Rename Paper to Parla Light"))
    );
    // A review comment on a file the diff no longer has shows here.
    assert!(
        texts(&tree)
            .iter()
            .any(|t| t.contains("This file is not in the diff any more."))
    );
}

#[test]
fn window_tabs_validate_with_a_large_timeline() {
    let fake = host();
    let mut data = window_data(&fake);
    let long = "A long comment line with `code` and **bold** words.\n\n".repeat(80);
    let timeline: Vec<api::TimelineItem> = (0..400)
        .map(|i| api::TimelineItem {
            kind: ["commented", "reviewed", "committed", "labeled"][i % 4].into(),
            author: format!("user{i}"),
            created: "2026-11-28T08:10:00Z".into(),
            text: long.clone(),
            detail: if i % 4 == 1 {
                "APPROVED".into()
            } else {
                "a41e9b2d0a1f".into()
            },
        })
        .collect();
    let commits: Vec<api::Commit> = (0..250)
        .map(|i| api::Commit {
            sha: format!("{i:040x}"),
            message_head: "m".repeat(300),
            author: format!("author{i}"),
            date: format!("2026-11-{:02}T08:10:00Z", 1 + i % 28),
            status: Some(cards::CheckState::Failed),
        })
        .collect();
    let runs: Vec<serde_json::Value> = (0..300)
        .map(|i| {
            serde_json::json!({
                "__typename": "CheckRun", "name": format!("check {i}"), "status": "COMPLETED",
                "conclusion": "FAILURE", "workflowName": "ci",
                "detailsUrl": format!("https://github.com/northwind/parla/actions/runs/1/job/{}", 100 + i),
            })
        })
        .collect();
    data.pr["statusCheckRollup"] = runs.into();
    let mut diff = String::new();
    for i in 0..300 {
        diff.push_str(&format!(
            "diff --git a/d{}/f{i}.rs b/d{}/f{i}.rs\n--- a/d{}/f{i}.rs\n+++ b/d{}/f{i}.rs\n@@ -1,1 +1,3 @@\n keep\n+added {i}\n+more {i}\n",
            i % 7, i % 7, i % 7, i % 7
        ));
    }
    data.diff = Some(panel::parse_diff(&diff));
    data.pr["body"] = "x".repeat(60_000).into();
    let state = window::WindowState {
        timeline: Some(timeline),
        commits: Some(commits),
        check: Some(window::checks::Detail {
            index: 0,
            steps: (0..300)
                .map(|i| api::Step {
                    name: format!("step {i} {}", "s".repeat(200)),
                    conclusion: "failure".into(),
                    number: i,
                })
                .collect(),
            annotations: (0..100)
                .map(|i| api::Annotation {
                    path: "p".repeat(300),
                    line: i,
                    level: "failure".into(),
                    message: "m".repeat(2_000),
                })
                .collect(),
        }),
        ..window::WindowState::default()
    };
    for tab in TABS {
        let tree = window::build(&data, &repo(), "385", tab, &state);
        view::validate(&tree).unwrap_or_else(|e| panic!("{tab:?}: {e:?}"));
    }
}

// ---- Review fixes: window forms, newest pages, merge gating, limits

fn button_look(tree: &ViewTree, id: &str) -> Option<view::ButtonLook> {
    tree.nodes.iter().find_map(|n| match &n.kind {
        NodeKind::Button(b) if n.id.as_deref() == Some(id) => Some(b.look),
        _ => None,
    })
}

fn confirm_id(post: ids::Post) -> String {
    ids::confirm_form(&repo(), "385", post)
}

#[test]
fn window_header_approve_confirms_then_posts() {
    let fake = host();
    let (calls, window, _) = open_window_with(&fake, |_| {});
    click(&fake, &window, "approve|northwind/parla|385").unwrap();
    assert!(posts(&calls).is_empty(), "the click wrote before asking");
    assert!(
        callouts(&fake.view_tree(&window).unwrap())
            .iter()
            .any(|(tone, text)| *tone == Tone::Warning && *text == strings::t("confirm-approve")),
        "no confirmation in the slot"
    );
    submit(
        &fake,
        &window,
        &confirm_id(ids::Post::Review(Review::Approve)),
        vec![
            (ids::SLOT_BODY, FieldValue::Text("Ship it".into())),
            (ids::POST_CONFIRM, FieldValue::Toggle(true)),
        ],
    )
    .unwrap();
    let writes = posts(&calls);
    assert_eq!(writes.len(), 1);
    assert_eq!(
        path_of(&writes[0]),
        "/repos/northwind/parla/pulls/385/reviews"
    );
    assert_eq!(body_of(&writes[0])["event"], "APPROVE");
    assert_eq!(body_of(&writes[0])["body"], "Ship it");
}

#[test]
fn window_header_request_changes_needs_text_then_posts() {
    let fake = host();
    let (calls, window, _) = open_window_with(&fake, |_| {});
    click(&fake, &window, "request-changes|northwind/parla|385").unwrap();
    assert!(
        callouts(&fake.view_tree(&window).unwrap())
            .iter()
            .any(|(_, text)| *text == strings::t("confirm-changes"))
    );
    let form = confirm_id(ids::Post::Review(Review::RequestChanges));
    submit(
        &fake,
        &window,
        &form,
        vec![
            (ids::SLOT_BODY, FieldValue::Text(String::new())),
            (ids::POST_CONFIRM, FieldValue::Toggle(true)),
        ],
    )
    .unwrap();
    assert!(posts(&calls).is_empty());
    assert!(
        fake.toasts()
            .contains(&(strings::t("write-first").to_string(), ToastKind::Warning))
    );
    submit(
        &fake,
        &window,
        &form,
        vec![
            (ids::SLOT_BODY, FieldValue::Text("Fix the docs".into())),
            (ids::POST_CONFIRM, FieldValue::Toggle(true)),
        ],
    )
    .unwrap();
    let writes = posts(&calls);
    assert_eq!(writes.len(), 1);
    assert_eq!(body_of(&writes[0])["event"], "REQUEST_CHANGES");
}

#[test]
fn window_reply_form_asks_then_posts_each_kind() {
    for (button, post, path, key, value) in [
        (
            ids::REPLY,
            ids::Post::Reply,
            "/repos/northwind/parla/issues/385/comments",
            "body",
            None,
        ),
        (
            ids::APPROVE,
            ids::Post::Review(Review::Approve),
            "/repos/northwind/parla/pulls/385/reviews",
            "event",
            Some("APPROVE"),
        ),
        (
            ids::REQUEST_CHANGES,
            ids::Post::Review(Review::RequestChanges),
            "/repos/northwind/parla/pulls/385/reviews",
            "event",
            Some("REQUEST_CHANGES"),
        ),
    ] {
        let fake = host();
        let (calls, window, _) = open_window_with(&fake, |_| {});
        submit(
            &fake,
            &window,
            &compose_form(),
            vec![
                (ids::BODY, FieldValue::Text("Looks right".into())),
                (button, FieldValue::Toggle(true)),
            ],
        )
        .unwrap();
        assert!(posts(&calls).is_empty(), "{button} wrote before asking");
        assert!(
            buttons(&fake.view_tree(&window).unwrap())
                .iter()
                .any(|(id, _)| id == ids::POST_CONFIRM),
            "{button}: no confirmation"
        );
        submit(
            &fake,
            &window,
            &confirm_id(post),
            vec![
                (ids::BODY, FieldValue::Text("Looks right".into())),
                (ids::POST_CONFIRM, FieldValue::Toggle(true)),
            ],
        )
        .unwrap();
        let writes = posts(&calls);
        assert_eq!(writes.len(), 1, "{button}");
        assert_eq!(path_of(&writes[0]), path);
        let body = body_of(&writes[0]);
        match value {
            Some(event) => assert_eq!(body[key], event),
            None => assert_eq!(body[key], "Looks right"),
        }
    }
}

#[test]
fn window_reply_form_cancel_draws_the_form_again() {
    let fake = host();
    let (calls, window, _) = open_window_with(&fake, |_| {});
    submit(
        &fake,
        &window,
        &compose_form(),
        vec![
            (ids::BODY, FieldValue::Text("Not yet".into())),
            (ids::REPLY, FieldValue::Toggle(true)),
        ],
    )
    .unwrap();
    submit(
        &fake,
        &window,
        &confirm_id(ids::Post::Reply),
        vec![
            (ids::BODY, FieldValue::Text("Not yet".into())),
            (ids::POST_CANCEL, FieldValue::Toggle(true)),
        ],
    )
    .unwrap();
    assert!(posts(&calls).is_empty());
    assert!(
        buttons(&fake.view_tree(&window).unwrap())
            .iter()
            .any(|(id, _)| id == ids::REPLY)
    );
}

#[test]
fn window_request_changes_without_text_warns_in_the_form() {
    let fake = host();
    let (calls, window, _) = open_window_with(&fake, |_| {});
    submit(
        &fake,
        &window,
        &compose_form(),
        vec![(ids::REQUEST_CHANGES, FieldValue::Toggle(true))],
    )
    .unwrap();
    assert!(posts(&calls).is_empty());
    assert_text(
        &fake.view_tree(&window).unwrap(),
        &strings::t("write-first"),
    );
}

const LINK_LAST: &str = r#"<https://api.github.com/repositories/1/x?per_page=100&page=2>; rel="next", <https://api.github.com/repositories/1/x?per_page=100&page=3>; rel="last""#;

fn paged(
    first: String,
    pages: Vec<(u32, String)>,
) -> impl Fn(&Request) -> Result<Response, Error> + 'static {
    move |request| {
        let path = path_of(request);
        if let Some(page) = path.split("&page=").nth(1) {
            let page: u32 = page.parse().unwrap();
            let body = pages.iter().find(|(p, _)| *p == page).expect("page");
            return ok(&body.1);
        }
        status(
            200,
            &first,
            vec![("Link".to_string(), LINK_LAST.to_string())],
        )
    }
}

fn comment_event(n: usize) -> serde_json::Value {
    serde_json::json!({
        "event": "commented", "user": {"login": format!("u{n}")},
        "created_at": "2026-11-28T08:00:00Z", "body": format!("c{n}")
    })
}

#[test]
fn timeline_reads_the_newest_page_by_the_link_header() {
    let fake = host();
    let old: Vec<_> = (0..100).map(comment_event).collect();
    let mid: Vec<_> = (100..200).map(comment_event).collect();
    let new: Vec<_> = (200..260).map(comment_event).collect();
    let calls = on_api(
        &fake,
        paged(
            serde_json::to_string(&old).unwrap(),
            vec![
                (3, serde_json::to_string(&new).unwrap()),
                (2, serde_json::to_string(&mid).unwrap()),
            ],
        ),
    );
    let items = api::timeline(&repo(), "385").unwrap();
    // The last page is full enough: the middle one is not read.
    assert_eq!(items.len(), 60);
    assert_eq!(items[0].text, "c200");
    assert_eq!(items[59].text, "c259");
    assert_eq!(
        paths(&calls),
        [
            "/repos/northwind/parla/issues/385/timeline?per_page=100",
            "/repos/northwind/parla/issues/385/timeline?per_page=100&page=3",
        ]
    );
}

#[test]
fn a_short_last_page_is_filled_from_the_one_before() {
    let fake = host();
    let old: Vec<_> = (0..100).map(comment_event).collect();
    let mid: Vec<_> = (100..200).map(comment_event).collect();
    let new: Vec<_> = (200..203).map(comment_event).collect();
    on_api(
        &fake,
        paged(
            serde_json::to_string(&old).unwrap(),
            vec![
                (3, serde_json::to_string(&new).unwrap()),
                (2, serde_json::to_string(&mid).unwrap()),
            ],
        ),
    );
    let items = api::timeline(&repo(), "385").unwrap();
    assert_eq!(items.len(), 103);
    assert_eq!(items[0].text, "c100");
    assert_eq!(items[102].text, "c202");
}

#[test]
fn commits_and_review_comments_read_the_newest_page_too() {
    let fake = host();
    let commit = |n: usize| {
        serde_json::json!({
            "sha": format!("{n:040x}"), "author": {"login": "a"},
            "commit": {"message": format!("m{n}"), "author": {"name": "a", "date": "2026-11-28T08:00:00Z"}}
        })
    };
    let old: Vec<_> = (0..100).map(commit).collect();
    let new: Vec<_> = (100..160).map(commit).collect();
    let respond = paged(
        serde_json::to_string(&old).unwrap(),
        vec![(3, serde_json::to_string(&new).unwrap())],
    );
    on_api(&fake, move |request| {
        if path_of(request).contains("/check-runs") {
            return ok(r#"{"check_runs":[]}"#);
        }
        if path_of(request).ends_with("/status") {
            return ok(r#"{"statuses":[]}"#);
        }
        respond(request)
    });
    let commits = api::pr_commits(&repo(), "385").unwrap();
    assert_eq!(commits.len(), 60);
    assert_eq!(commits[0].message_head, "m100");
    assert_eq!(commits[59].message_head, "m159");
    let comment = |n: usize| {
        serde_json::json!({
            "path": "a.rs", "line": 1, "side": "RIGHT", "user": {"login": "a"},
            "body": format!("r{n}"), "created_at": "2026-11-28T08:00:00Z"
        })
    };
    let old: Vec<_> = (0..100).map(comment).collect();
    let new: Vec<_> = (100..160).map(comment).collect();
    on_api(
        &fake,
        paged(
            serde_json::to_string(&old).unwrap(),
            vec![(3, serde_json::to_string(&new).unwrap())],
        ),
    );
    let comments = api::review_comments(&repo(), "385").unwrap();
    assert_eq!(comments.len(), 60);
    assert_eq!(comments[0].body, "r100");
}

fn merge_menu(data: &panel::PanelData) -> (bool, Option<String>) {
    let header = window_of(data, window::WindowTab::Files, false)
        .header
        .unwrap();
    (header.menu[0].disabled, header.menu[0].note.clone())
}

#[test]
fn merge_follows_the_mergeable_state() {
    let fake = host();
    let mut data = window_data(&fake);
    for state in ["clean", "unstable", "has_hooks", "behind"] {
        data.pr["mergeable_state"] = state.into();
        assert_eq!(merge_menu(&data), (false, None), "{state}");
        let tree = window::build(
            &data,
            &repo(),
            "385",
            window::WindowTab::Conversation,
            &window::WindowState::default(),
        );
        assert!(
            callouts(&tree)
                .iter()
                .all(|(tone, _)| *tone != Tone::Warning),
            "{state} shows a banner"
        );
    }
    for state in ["dirty", "blocked"] {
        data.pr["mergeable_state"] = state.into();
        assert_eq!(
            merge_menu(&data),
            (true, Some("Not ready to merge".into())),
            "{state}"
        );
    }
    for state in ["unknown", ""] {
        data.pr["mergeable_state"] = state.into();
        assert_eq!(
            merge_menu(&data),
            (true, Some("Checking whether it can be merged".into())),
            "{state:?}"
        );
        let tree = window::build(
            &data,
            &repo(),
            "385",
            window::WindowTab::Conversation,
            &window::WindowState::default(),
        );
        assert!(
            callouts(&tree)
                .iter()
                .any(|(_, text)| text == "Checking whether it can be merged")
        );
    }
    data.pr["mergeable_state"] = "behind".into();
    data.pr["isDraft"] = true.into();
    // A draft offers no Merge at all.
    let header = window_of(&data, window::WindowTab::Files, false)
        .header
        .unwrap();
    assert!(header.menu.iter().all(|m| !m.id.ends_with("|merge")));
    // The panel header follows the same rule.
    data.pr["isDraft"] = false.into();
    data.pr["mergeable_state"] = "unstable".into();
    let tree = panel::panel(&data, &repo(), "385");
    assert!(!tree.header.unwrap().menu[0].disabled);
}

#[test]
fn a_failed_window_retries_in_the_window() {
    let fake = host();
    let failing = Rc::new(std::cell::Cell::new(true));
    let flag = failing.clone();
    on_api(&fake, move |request| {
        let path = path_of(request);
        if flag.get() && path == "/repos/northwind/parla/pulls/385" && !accepts_diff(request) {
            return status(500, "", Vec::new());
        }
        api_ok(request)
    });
    click(&fake, VIEW, "open-window|northwind/parla|385").unwrap();
    let (window, tree) = opened_window(&fake);
    assert!(
        buttons(&tree)
            .iter()
            .any(|(id, _)| id == "refresh-panel|northwind/parla|385")
    );
    failing.set(false);
    click(&fake, &window, "refresh-panel|northwind/parla|385").unwrap();
    let tree = fake.view_tree(&window).unwrap();
    let header = tree.header.expect("a header");
    assert!(
        header
            .actions
            .iter()
            .any(|a| a.id.starts_with("back-to-panel")),
        "the panel was drawn in the window"
    );
    assert!(
        !fake
            .ui_calls()
            .iter()
            .any(|call| matches!(call, UiCall::OpenPanel { .. })),
        "Retry opened the panel"
    );
    // The window is a normal one now: its tabs work.
    tab_event(&fake, &window, 1);
}

#[test]
fn a_third_window_says_why_it_did_not_open() {
    let fake = host();
    on_api(&fake, api_ok);
    click(&fake, VIEW, "open-window|northwind/parla|385").unwrap();
    click(&fake, VIEW, "open-window|northwind/parla|386").unwrap();
    click(&fake, VIEW, "open-window|northwind/parla|387").unwrap();
    let opens = fake
        .ui_calls()
        .iter()
        .filter(|call| matches!(call, UiCall::OpenWindow { .. }))
        .count();
    assert_eq!(opens, 2);
    assert!(fake.toasts().contains(&(
        "Two pull request windows are open. Close one to open another.".to_string(),
        ToastKind::Warning
    )));
}

#[test]
fn commits_tab_shows_the_newest_and_says_it_cut() {
    let fake = host();
    let data = window_data(&fake);
    let commits: Vec<api::Commit> = (0..80)
        .map(|i| api::Commit {
            sha: format!("{i:040x}"),
            message_head: format!("commit number {i}"),
            author: "atanaka".into(),
            date: "2026-11-28T08:10:00Z".into(),
            status: None,
        })
        .collect();
    let state = window::WindowState {
        commits: Some(commits),
        ..window::WindowState::default()
    };
    let tree = window::build(&data, &repo(), "385", window::WindowTab::Commits, &state);
    view::validate(&tree).unwrap();
    assert!(!texts(&tree).iter().any(|t| t == "commit number 19"));
    assert_text(&tree, "commit number 20");
    assert_text(&tree, "commit number 79");
    assert_text(&tree, "Showing the latest 60 of 80 commits.");
}

#[test]
fn rerun_without_a_failed_run_says_so() {
    let fake = host();
    let (calls, window, _) = open_window_with(&fake, |_| {});
    click(&fake, &window, "menu|northwind/parla|385|rerun-failed").unwrap();
    click(
        &fake,
        &window,
        "menu-confirm|northwind/parla|385|rerun-failed",
    )
    .unwrap();
    assert_eq!(window_writes(&calls), 0);
    assert!(
        fake.toasts()
            .contains(&("No failed checks to re-run".to_string(), ToastKind::Warning))
    );
}

#[test]
fn close_confirmation_is_a_danger_step_with_its_own_label() {
    let fake = host();
    let (_, window, _) = open_window_with(&fake, |_| {});
    click(&fake, &window, "menu|northwind/parla|385|close").unwrap();
    let tree = fake.view_tree(&window).unwrap();
    assert!(
        callouts(&tree)
            .iter()
            .any(|(tone, text)| *tone == Tone::Danger && text.starts_with("Closes the pull"))
    );
    let id = "menu-confirm|northwind/parla|385|close";
    assert!(buttons(&tree).contains(&(id.to_string(), "Close pull request".to_string())));
    assert_eq!(button_look(&tree, id), Some(view::ButtonLook::Danger));
    // Merge keeps the warning step.
    click(&fake, &window, "menu-cancel").unwrap();
    click(&fake, &window, "menu|northwind/parla|385|merge").unwrap();
    assert!(
        callouts(&fake.view_tree(&window).unwrap())
            .iter()
            .all(|(tone, _)| *tone != Tone::Danger)
    );
}

#[test]
fn rerun_job_confirmation_names_the_job_action() {
    let fake = host();
    on_api(&fake, failed_checks_api);
    click(&fake, VIEW, "open-window|northwind/parla|385").unwrap();
    let (window, _) = opened_window(&fake);
    tab_event(&fake, &window, 2);
    click(&fake, &window, "rerun-job|northwind/parla|385|8800002").unwrap();
    let tree = fake.view_tree(&window).unwrap();
    assert!(buttons(&tree).contains(&(
        "rerun-job-confirm|northwind/parla|385|8800002".to_string(),
        "Re-run job".to_string()
    )));
}

#[test]
fn every_window_tab_at_its_caps_fits_the_tree_limits() {
    let fake = host();
    let mut data = window_data(&fake);
    let long = "Words with `code` and **bold** and a [link](https://example.com).\n\n".repeat(40);
    let timeline: Vec<api::TimelineItem> = (0..60)
        .map(|i| api::TimelineItem {
            kind: ["commented", "reviewed"][i % 2].into(),
            author: "a".repeat(80),
            created: "2026-11-28T08:10:00Z".into(),
            text: long.clone(),
            detail: "COMMENTED".into(),
        })
        .collect();
    let commits: Vec<api::Commit> = (0..100)
        .map(|i| api::Commit {
            sha: format!("{i:040x}"),
            message_head: "m".repeat(300),
            author: "b".repeat(100),
            date: format!("2026-11-{:02}T08:10:00Z", 1 + i % 28),
            status: Some(cards::CheckState::Failed),
        })
        .collect();
    let runs: Vec<serde_json::Value> = (0..100)
        .map(|i| {
            serde_json::json!({
                "__typename": "CheckRun", "name": "n".repeat(250), "status": "COMPLETED",
                "conclusion": "FAILURE", "workflowName": "ci",
                "detailsUrl": format!("https://github.com/northwind/parla/actions/runs/1/job/{}", 100 + i),
            })
        })
        .collect();
    data.pr["statusCheckRollup"] = runs.into();
    data.pr["requested_reviewers"] = (0..40)
        .map(|i| serde_json::json!({ "login": format!("reviewer-with-a-long-name-{i}") }))
        .collect::<Vec<_>>()
        .into();
    data.pr["mergeable_state"] = "dirty".into();
    let mut diff = String::new();
    for i in 0..300 {
        if i % 2 == 0 {
            diff.push_str(&format!(
                "diff --git a/img/{i}.png b/img/{i}.png\nBinary files a/img/{i}.png and b/img/{i}.png differ\n"
            ));
        } else {
            diff.push_str(&format!(
                "diff --git a/d/f{i}.rs b/d/f{i}.rs\n--- a/d/f{i}.rs\n+++ b/d/f{i}.rs\n@@ -1,1 +1,3 @@\n keep\n+added {i}\n+more {i}\n"
            ));
        }
    }
    data.diff = Some(panel::parse_diff(&diff));
    data.pr["changedFiles"] = 300.into();
    let state = window::WindowState {
        timeline: Some(timeline),
        commits: Some(commits),
        check: Some(window::checks::Detail {
            index: 0,
            steps: (0..60)
                .map(|i| api::Step {
                    name: format!("step {i} {}", "s".repeat(250)),
                    conclusion: "failure".into(),
                    number: i,
                })
                .collect(),
            annotations: (0..80)
                .map(|i| api::Annotation {
                    path: "p".repeat(300),
                    line: i,
                    level: "failure".into(),
                    message: "m".repeat(700),
                })
                .collect(),
        }),
        ..window::WindowState::default()
    };
    for tab in TABS {
        let tree = window::build(&data, &repo(), "385", tab, &state);
        view::validate(&tree).unwrap_or_else(|e| panic!("{tab:?}: {e:?}"));
        assert!(tree.nodes.len() < 2_000, "{tab:?}: {}", tree.nodes.len());
    }
}

// Which actions show, by state and by who looks.

#[derive(Clone, Copy, Debug)]
enum PrState {
    Open,
    Draft,
    Closed,
    Merged,
}

#[derive(Clone, Copy, Debug)]
struct Who {
    name: &'static str,
    author: bool,
    /// GitHub's `viewerCanClose` / `viewerCanReopen`.
    can_close: bool,
    permission: &'static str,
    archived: bool,
    /// GitHub did not answer who the viewer is.
    unknown: bool,
}

const fn who(name: &'static str, author: bool, can_close: bool, permission: &'static str) -> Who {
    Who {
        name,
        author,
        can_close,
        permission,
        archived: false,
        unknown: false,
    }
}

const MAINTAINER: Who = who("maintainer", false, true, "WRITE");
const AUTHOR: Who = who("author with write", true, true, "ADMIN");
const OUTSIDE_AUTHOR: Who = who("author without write", true, true, "READ");
const READER: Who = who("reader", false, false, "READ");
const TRIAGE: Who = who("triage", false, true, "TRIAGE");
const ARCHIVED: Who = Who {
    archived: true,
    ..who("archived repository", false, false, "ADMIN")
};
const UNKNOWN: Who = Who {
    unknown: true,
    ..who("unknown viewer", false, false, "")
};

/// A panel for the fixture pull request in `state`, seen by `who`.
fn respond_as(
    state: PrState,
    who: Who,
    locked: bool,
) -> impl Fn(&Request) -> Result<Response, Error> + 'static {
    move |request| {
        let path = path_of(request);
        if path.ends_with("/check-runs?per_page=100") {
            return ok(PR_CHECKS_FAILED);
        }
        if path.contains("/actions/runs/7700002048/jobs") {
            return ok(JOBS_FAILED);
        }
        if path.ends_with("/annotations?per_page=100") {
            return ok(ANNOTATIONS);
        }
        if path == "/graphql" {
            return if who.unknown {
                ok(r#"{"data":null,"errors":[{"type":"FORBIDDEN","message":"no"}]}"#)
            } else {
                ok(viewer_data(
                    who.author,
                    who.can_close,
                    who.can_close,
                    who.permission,
                    who.archived,
                ))
            };
        }
        if path == "/repos/northwind/parla/pulls/385"
            && request.method == Method::Get
            && !accepts_diff(request)
        {
            let mut pr: serde_json::Value = serde_json::from_str(PR_PANEL).unwrap();
            pr["mergeable_state"] = "clean".into();
            pr["locked"] = locked.into();
            match state {
                PrState::Open => {}
                PrState::Draft => pr["draft"] = true.into(),
                PrState::Closed => pr["state"] = "closed".into(),
                PrState::Merged => {
                    pr["state"] = "closed".into();
                    pr["merged"] = true.into();
                }
            }
            return ok(pr.to_string());
        }
        api_ok(request)
    }
}

/// Every action a tree offers: menu items, header actions and buttons, by
/// their short name.
fn offered(tree: &ViewTree) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    if let Some(header) = &tree.header {
        for item in header.menu.iter().filter(|m| !m.disabled) {
            out.push(format!("menu:{}", item.id.rsplit('|').next().unwrap()));
        }
        for action in &header.actions {
            let name = action.id.split('|').next().unwrap();
            if name == "approve" || name == "request-changes" {
                out.push(format!("header:{name}"));
            }
        }
    }
    for (id, _) in buttons(tree) {
        let name = id.split('|').next().unwrap();
        if ["reply", "approve", "request-changes", "rerun-job"].contains(&name) {
            out.push(name.to_string());
        }
    }
    out.sort();
    out
}

fn sorted(menu: &[&str], extra: &[&str]) -> Vec<String> {
    let mut out: Vec<String> = menu.iter().map(|m| format!("menu:{m}")).collect();
    out.extend(extra.iter().map(|e| e.to_string()));
    out.sort();
    out
}

/// (state, who, menu items, reply, review, re-run job)
type Row = (PrState, Who, &'static [&'static str], bool, bool, bool);

#[rustfmt::skip]
fn table() -> Vec<Row> {
    use PrState::{Closed, Draft, Merged, Open};
    vec![
        (Open,   MAINTAINER, &["merge", "draft", "rerun-failed", "copy-branch", "close"], true, true, true),
        (Draft,  MAINTAINER, &["rerun-failed", "copy-branch", "close"], true, true, true),
        (Closed, MAINTAINER, &["rerun-failed", "copy-branch", "reopen"], true, false, true),
        (Merged, MAINTAINER, &["rerun-failed", "copy-branch"], true, false, true),
        (Open,   AUTHOR, &["merge", "draft", "rerun-failed", "copy-branch", "close"], true, false, true),
        (Draft,  AUTHOR, &["rerun-failed", "copy-branch", "close"], true, false, true),
        (Closed, AUTHOR, &["rerun-failed", "copy-branch", "reopen"], true, false, true),
        (Merged, AUTHOR, &["rerun-failed", "copy-branch"], true, false, true),
        (Open,   OUTSIDE_AUTHOR, &["draft", "copy-branch", "close"], true, false, false),
        (Draft,  OUTSIDE_AUTHOR, &["copy-branch", "close"], true, false, false),
        (Closed, OUTSIDE_AUTHOR, &["copy-branch", "reopen"], true, false, false),
        (Merged, OUTSIDE_AUTHOR, &["copy-branch"], true, false, false),
        (Open,   READER, &["copy-branch"], true, true, false),
        (Draft,  READER, &["copy-branch"], true, true, false),
        (Closed, READER, &["copy-branch"], true, false, false),
        (Merged, READER, &["copy-branch"], true, false, false),
        (Open,   TRIAGE, &["copy-branch", "close"], true, true, false),
        (Draft,  TRIAGE, &["copy-branch", "close"], true, true, false),
        (Closed, TRIAGE, &["copy-branch", "reopen"], true, false, false),
        (Merged, TRIAGE, &["copy-branch"], true, false, false),
        (Open,   ARCHIVED, &["copy-branch"], false, false, false),
        (Closed, ARCHIVED, &["copy-branch"], false, false, false),
        (Open,   UNKNOWN, &["copy-branch"], true, false, false),
        (Closed, UNKNOWN, &["copy-branch"], true, false, false),
    ]
}

#[test]
fn panel_and_window_offer_only_what_is_allowed() {
    let mut wrong = Vec::new();
    for (state, who, menu, reply, review, rerun_job) in table() {
        let fake = host();
        on_api(&fake, respond_as(state, who, false));
        let (panel, _) = open_panel(&fake);
        let mut extra = Vec::new();
        if reply {
            extra.push("reply");
        }
        if review {
            extra.extend(["approve", "request-changes"]);
        }
        let got = offered(&shown(&fake, &panel));
        let want = sorted(menu, &extra);
        if got != want {
            wrong.push(format!(
                "panel {state:?} {}: {got:?}, want {want:?}",
                who.name
            ));
        }

        click(&fake, VIEW, "open-window|northwind/parla|385").unwrap();
        let (window, _) = opened_window(&fake);
        fake.set_invocation(Invocation::UserAction);
        GithubPreviewer::view_event(
            window.clone(),
            Event::Tab(IndexEvent {
                node: "tab|northwind/parla|385".into(),
                index: 2,
            }),
        )
        .unwrap();
        if review {
            extra.extend(["header:approve", "header:request-changes"]);
        }
        if rerun_job {
            extra.push("rerun-job");
        }
        let got = offered(&fake.view_tree(&window).unwrap());
        let want = sorted(menu, &extra);
        if got != want {
            wrong.push(format!(
                "window {state:?} {}: {got:?}, want {want:?}",
                who.name
            ));
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

#[test]
fn a_locked_conversation_takes_no_post_without_write_access() {
    for (who, allowed) in [(READER, false), (MAINTAINER, true)] {
        let fake = host();
        on_api(&fake, respond_as(PrState::Open, who, true));
        let (panel, _) = open_panel(&fake);
        let got = offered(&shown(&fake, &panel));
        assert_eq!(got.contains(&"reply".to_string()), allowed, "{got:?}");
        assert_eq!(got.contains(&"approve".to_string()), allowed, "{got:?}");
    }
}

#[test]
fn a_stale_click_on_an_action_no_longer_allowed_writes_nothing() {
    let fake = host();
    let calls = on_api(&fake, respond_as(PrState::Closed, AUTHOR, false));
    let (panel, _) = open_panel(&fake);
    for item in ["merge", "close", "draft"] {
        click(&fake, &panel, &format!("menu|northwind/parla|385|{item}")).unwrap();
        click(
            &fake,
            &panel,
            &format!("menu-confirm|northwind/parla|385|{item}"),
        )
        .unwrap();
    }
    let confirm = crate::ids::confirm_form(&repo(), "385", ids::Post::Review(Review::Approve));
    submit(
        &fake,
        &panel,
        &confirm,
        vec![(ids::POST_CONFIRM, FieldValue::Toggle(true))],
    )
    .unwrap();
    assert_eq!(window_writes(&calls), 0);
}

#[test]
fn a_closed_pull_request_can_be_reopened_after_confirmation() {
    let fake = host();
    let respond = respond_as(PrState::Closed, MAINTAINER, false);
    let calls = on_api(&fake, move |request| {
        if request.method == Method::Patch {
            return ok("{}");
        }
        respond(request)
    });
    let (panel, _) = open_panel(&fake);
    click(&fake, &panel, "menu|northwind/parla|385|reopen").unwrap();
    assert_eq!(window_writes(&calls), 0);
    click(&fake, &panel, "menu-confirm|northwind/parla|385|reopen").unwrap();
    let patch = calls
        .borrow()
        .iter()
        .find(|r| r.method == Method::Patch)
        .cloned()
        .expect("a PATCH");
    assert_eq!(path_of(&patch), "/repos/northwind/parla/pulls/385");
    assert_eq!(body_json(&patch), serde_json::json!({"state":"open"}));
    assert!(
        fake.toasts()
            .contains(&("Pull request reopened".to_string(), ToastKind::Success))
    );
}

#[test]
fn an_issue_card_offers_no_actions() {
    for state in ["open", "closed"] {
        let fake = host();
        on_api(&fake, move |_| {
            let mut issue: serde_json::Value = serde_json::from_str(ISSUE).unwrap();
            issue["state"] = state.into();
            ok(issue.to_string())
        });
        let card = render_in(&fake, ISSUE_URL);
        assert!(buttons(&card.tree).is_empty(), "{state}");
    }
}

// Repository cards.

const REPO: &str = include_str!("../tests/fixtures/repo.json");
const README: &str = include_str!("../tests/fixtures/readme.md");
const REPO_URL: &str = "https://github.com/northwind/parla";

fn repo_api(request: &Request) -> Result<Response, Error> {
    match path_of(request) {
        "/repos/northwind/parla" => ok(REPO),
        "/repos/northwind/parla/readme" => ok(README),
        _ => api_ok(request),
    }
}

#[test]
fn repository_card() {
    let fake = host();
    let calls = on_api(&fake, repo_api);
    let rendered = render_in(&fake, REPO_URL);
    let tree = &rendered.tree;
    assert_eq!(
        paths(&calls),
        ["/repos/northwind/parla", "/repos/northwind/parla/readme"]
    );
    assert_text(tree, "northwind/parla");
    assert_text(tree, "A light desktop chat client");
    assert_text(tree, "1234 stars · 1 fork · Rust · updated 2 hours ago");
    for topic in ["chat", "gpui", "desktop"] {
        assert_text(tree, topic);
    }
    // The README is short: its first section only.
    assert!(texts(tree).iter().any(|t| t.contains("open-source chat")));
    assert!(!texts(tree).iter().any(|t| t.contains("Mozilla")));
    assert_eq!(
        buttons(tree),
        [(format!("readme|more|{REPO_URL}"), "Show more".to_string())]
    );
    // The header is the one row of a selectable list: the host tints the
    // whole card and a click opens the repository.
    let list = tree
        .nodes
        .iter()
        .find(|n| matches!(&n.kind, NodeKind::List(l) if l.selectable))
        .expect("a selectable list");
    let open = format!("open|{REPO_URL}");
    assert_eq!(list.id.as_deref(), Some(open.as_str()));
    assert_eq!(rendered.cache_seconds, 600);
    assert!(!fake.fire_refresh(VIEW), "a repository card never polls");
    select_card(&fake, &open).unwrap();
    assert!(
        fake.ui_calls()
            .iter()
            .any(|c| matches!(c, UiCall::OpenUrl { url } if url == REPO_URL)),
        "{:?}",
        fake.ui_calls()
    );
}

#[test]
fn repository_readme_expands_and_collapses() {
    let fake = host();
    on_api(&fake, repo_api);
    render_in(&fake, REPO_URL);
    click(&fake, VIEW, &format!("readme|more|{REPO_URL}")).unwrap();
    let full = last_update(&fake, VIEW);
    assert!(texts(&full).iter().any(|t| t.contains("Mozilla")));
    assert_eq!(
        buttons(&full),
        [(format!("readme|less|{REPO_URL}"), "Show less".to_string())]
    );
    click(&fake, VIEW, &format!("readme|less|{REPO_URL}")).unwrap();
    let short = last_update(&fake, VIEW);
    assert!(!texts(&short).iter().any(|t| t.contains("Mozilla")));
}

#[test]
fn repository_readme_failure_is_shown_and_can_be_retried() {
    let fake = host();
    let failing = Rc::new(RefCell::new(false));
    let fail_readme = failing.clone();
    on_api(&fake, move |request| {
        if path_of(request) == "/repos/northwind/parla/readme" && *fail_readme.borrow() {
            status(500, r#"{"message":"Server Error"}"#, Vec::new())
        } else {
            repo_api(request)
        }
    });
    render_in(&fake, REPO_URL);
    *failing.borrow_mut() = true;
    let more = format!("readme|more|{REPO_URL}");
    click(&fake, VIEW, &more).unwrap();
    let failed = last_update(&fake, VIEW);
    assert_text(&failed, "Could not load this preview");
    assert_eq!(buttons(&failed), [(more.clone(), "Retry".to_string())]);

    *failing.borrow_mut() = false;
    click(&fake, VIEW, &more).unwrap();
    let full = last_update(&fake, VIEW);
    assert!(texts(&full).iter().any(|t| t.contains("Mozilla")));
    assert_eq!(
        buttons(&full),
        [(format!("readme|less|{REPO_URL}"), "Show less".to_string())]
    );
}

#[test]
fn repository_readme_keeps_its_expansion_when_rendered_again() {
    let fake = host();
    on_api(&fake, repo_api);
    render_in(&fake, REPO_URL);
    click(&fake, VIEW, &format!("readme|more|{REPO_URL}")).unwrap();
    let full = render_in(&fake, REPO_URL).tree;
    assert!(
        texts(&full).iter().any(|t| t.contains("Mozilla")),
        "a refresh did not shorten the open README"
    );
    assert_eq!(
        buttons(&full),
        [(format!("readme|less|{REPO_URL}"), "Show less".to_string())]
    );

    click(&fake, VIEW, &format!("readme|less|{REPO_URL}")).unwrap();
    let short = render_in(&fake, REPO_URL).tree;
    assert!(!texts(&short).iter().any(|t| t.contains("Mozilla")));
}

#[test]
fn an_open_readme_stays_open_for_a_link_written_another_way() {
    let fake = host();
    on_api(&fake, repo_api);
    // The host hands over the link as written; the buttons carry the
    // canonical one.
    for link in [
        format!("{REPO_URL}/"),
        format!("{REPO_URL}?tab=readme-ov-file"),
    ] {
        render_in(&fake, &link);
        click(&fake, VIEW, &format!("readme|more|{REPO_URL}")).unwrap();
        let full = render_in(&fake, &link).tree;
        assert_eq!(
            buttons(&full),
            [(format!("readme|less|{REPO_URL}"), "Show less".to_string())],
            "{link}"
        );
        click(&fake, VIEW, &format!("readme|less|{REPO_URL}")).unwrap();
    }
}

#[test]
fn an_open_readme_that_cannot_load_again_offers_a_retry() {
    let fake = host();
    let failing = Rc::new(RefCell::new(false));
    let fail_readme = failing.clone();
    on_api(&fake, move |request| {
        if path_of(request) == "/repos/northwind/parla/readme" && *fail_readme.borrow() {
            status(500, r#"{"message":"Server Error"}"#, Vec::new())
        } else {
            repo_api(request)
        }
    });
    render_in(&fake, REPO_URL);
    let more = format!("readme|more|{REPO_URL}");
    click(&fake, VIEW, &more).unwrap();
    *failing.borrow_mut() = true;
    let failed = render_in(&fake, REPO_URL).tree;
    assert_text(&failed, "Could not load this preview");
    assert_eq!(buttons(&failed), [(more, "Retry".to_string())]);
}

#[test]
fn repository_without_a_readme_or_with_a_short_one_has_no_button() {
    for readme in [None, Some("Just one line.")] {
        let fake = host();
        on_api(&fake, move |request| {
            if path_of(request) == "/repos/northwind/parla/readme" {
                return match readme {
                    Some(text) => ok(text),
                    None => status(404, r#"{"message":"Not Found"}"#, Vec::new()),
                };
            }
            repo_api(request)
        });
        let tree = render_in(&fake, REPO_URL).tree;
        assert_text(&tree, "northwind/parla");
        assert!(buttons(&tree).is_empty());
    }
}

/// An empty tree draws no card: the message keeps its plain link.
#[test]
fn a_repository_github_does_not_show_leaves_the_plain_link() {
    for (code, message) in [
        (404, "Not Found"),
        (403, "API rate limit exceeded"),
        (429, "Too Many Requests"),
        (500, "Server Error"),
    ] {
        let fake = host();
        let body = format!(r#"{{"message":"{message}"}}"#);
        on_api(&fake, move |_| status(code, &body, Vec::new()));
        let rendered = render_in(&fake, REPO_URL);
        assert_eq!(rendered.tree.nodes.len(), 1, "{code}");
        assert!(
            fake.ui_calls().is_empty(),
            "no toast: {:?}",
            fake.ui_calls()
        );
    }
}

#[test]
fn a_two_segment_page_that_is_no_repository_draws_nothing() {
    let fake = host();
    let calls = on_api(&fake, api_ok);
    let tree = render_in(&fake, "https://github.com/orgs/northwind").tree;
    assert_eq!(tree.nodes.len(), 1);
    assert!(paths(&calls).is_empty());
}
