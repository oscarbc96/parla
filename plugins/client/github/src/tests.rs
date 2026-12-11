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
const PR_DIFF: &str = include_str!("../tests/fixtures/pr.diff");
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

fn host_signed_out() -> FakeHost {
    let fake = FakeHost::from_manifest(MANIFEST);
    fake.set_now(time::parse(NOW).unwrap());
    fake.add_view(VIEW);
    fake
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
    click(fake, VIEW, "open-panel|northwind/parla|385").unwrap();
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
        .filter(|request| request.method == Method::Post)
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
        "https://github.com/northwind/parla",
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
                "open-panel|northwind/parla|385".to_string(),
                "Open PR panel".to_string()
            ),
            (
                "copy-checkout|385".to_string(),
                "gh pr checkout 385".to_string()
            ),
            (format!("open|{PR_URL}"), "Open in browser".to_string()),
        ]
    );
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
    assert_text(&rendered.tree, strings::CODE_OFF);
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
fn not_signed_in_card_offers_sign_in_and_retry() {
    let fake = host_signed_out();
    let calls = on_api(&fake, api_ok);
    let rendered = render_in(&fake, PR_URL);
    assert!(calls.borrow().is_empty(), "no request without a token");
    assert_text(&rendered.tree, strings::NOT_SIGNED_IN_TITLE);
    assert_eq!(
        buttons(&rendered.tree),
        [
            (ids::SIGN_IN.to_string(), strings::SIGN_IN.to_string()),
            (format!("retry|{PR_URL}"), strings::RETRY.to_string()),
        ]
    );
}

#[test]
fn rate_limit_not_found_and_offline_cards() {
    for (response, wanted) in [
        (
            status(
                403,
                r#"{"message":"API rate limit exceeded"}"#,
                vec![("x-ratelimit-remaining".into(), "0".into())],
            ),
            strings::TOO_MANY,
        ),
        (
            status(404, r#"{"message":"Not Found"}"#, Vec::new()),
            strings::NOT_FOUND,
        ),
        (Err(Error::Offline), strings::OFFLINE),
    ] {
        let fake = host();
        on_api(&fake, move |_| response.clone());
        let rendered = render_in(&fake, PR_URL);
        assert_text(&rendered.tree, wanted);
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
    assert_text(&tree, strings::LOGIN_WAITING);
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
    assert_text(&shown(&fake, &panel), strings::LOGIN_SIGNED_IN_TITLE);
    assert_eq!(
        fake.toasts(),
        [(
            strings::LOGIN_SIGNED_IN_TITLE.to_string(),
            ToastKind::Success
        )]
    );
}

#[test]
fn login_without_a_built_in_client_id_says_so() {
    let tree = login::not_configured().build();
    view::validate(&tree).unwrap();
    assert_text(&tree, strings::LOGIN_NOT_CONFIGURED_TITLE);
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
    for (body, title) in [
        (r#"{"error":"expired_token"}"#, strings::LOGIN_EXPIRED_TITLE),
        (r#"{"error":"access_denied"}"#, strings::LOGIN_DENIED_TITLE),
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
        assert_text(&shown(&fake, &panel), title);
        assert!(!api::signed_in());
    }
}

#[test]
fn sign_out_removes_the_token() {
    let fake = host();
    click(&fake, VIEW, ids::SIGN_IN).unwrap();
    let (panel, _) = opened_panel(&fake);
    assert_text(&shown(&fake, &panel), strings::LOGIN_SIGNED_IN_TITLE);
    click(&fake, &panel, ids::LOGIN_SIGNOUT).unwrap();
    assert!(!api::signed_in());
    assert_text(&shown(&fake, &panel), strings::LOGIN_SIGNED_OUT_TITLE);
}

// Panel.

#[test]
fn panel_opens_with_four_tabs() {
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
        ]
    );
    let tabs = tree.nodes.iter().find_map(|node| match &node.kind {
        NodeKind::Tabs(labels) => Some((node.id.clone().unwrap(), labels.clone())),
        _ => None,
    });
    assert_eq!(
        tabs,
        Some((
            "tab|northwind/parla|385".to_string(),
            vec![
                "Overview".to_string(),
                "Files 14".to_string(),
                "Checks 1".to_string(),
                "Conversation 3".to_string()
            ]
        ))
    );
    assert_text(
        &tree,
        "#385 feat(themes): Parla Light and Parla Dark brand themes as defaults",
    );
    assert_text(&tree, "jweber wants to merge 1 commit into main");
    assert_text(
        &tree,
        "Makes Parla Light and Parla Dark the default themes.",
    );
    assert_text(&tree, "+142 \u{2212}37 · 14 files · 1 commit");
    assert_text(&tree, "assets/themes  +214 \u{2212}186");
    assert_text(&tree, "parla.json  +214 \u{2212}186");
    assert_text(&tree, "docs/design/logo.png");
    assert_text(&tree, "Binary file");
    let badges = badges(&tree);
    assert_eq!(
        badges
            .iter()
            .filter(|b| **b == ("Passed".to_string(), Tone::Success))
            .count(),
        12
    );
    assert!(badges.contains(&("Failed".to_string(), Tone::Danger)));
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
    assert_text(&tree, "via api.github.com · 09:14 UTC");
    let button_ids: Vec<String> = buttons(&tree).into_iter().map(|(id, _)| id).collect();
    for wanted in [
        "reply".to_string(),
        "approve".to_string(),
        "request-changes".to_string(),
        "refresh-panel|northwind/parla|385".to_string(),
    ] {
        assert!(button_ids.contains(&wanted), "{wanted} in {button_ids:?}");
    }
    assert_eq!(button_ids.len(), 7);
    // The panel's own view is what the host holds.
    assert_eq!(
        fake.view_tree(&panel).unwrap().nodes.len(),
        tree.nodes.len()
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
    assert_text(
        &last_update(&fake, &panel),
        "via api.github.com · 09:16 UTC",
    );
    assert_eq!(calls.borrow().len(), before * 2);

    // Another pull request reuses the open panel.
    click(&fake, VIEW, "open-panel|northwind/parla|77").unwrap();
    assert_text(
        &last_update(&fake, &panel),
        "via api.github.com · 09:16 UTC",
    );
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
    assert_text(&tree, strings::DIFF_UNAVAILABLE);
}

#[test]
fn panel_shows_a_failure_with_retry() {
    let fake = host();
    on_api(&fake, |_| {
        status(404, r#"{"message":"Not Found"}"#, Vec::new())
    });
    let (panel, tree) = open_panel(&fake);
    assert_text(&tree, strings::NOT_FOUND);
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
            .any(|(tone, text)| *tone == Tone::Warning && text == strings::CONFIRM_REPLY)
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
        [(strings::REPLY_POSTED.to_string(), ToastKind::Success)]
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
    assert_text(&shown(&fake, &panel), strings::WRITE_FIRST);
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
        if request.method == Method::Post {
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
    assert_text(&tree, strings::CONFIRM_ISSUE);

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
    assert_text(&shown(&fake, &panel), strings::ISSUE_REPO_FIRST);
}

// Pure helpers.

#[test]
fn timestamps() {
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
    assert_eq!(cards::language("src/theme.rs"), ("Rust", Some("rust")));
    assert_eq!(
        cards::language("a/b/Dockerfile"),
        ("Dockerfile", Some("dockerfile"))
    );
    assert_eq!(cards::language("x.TSX"), ("TypeScript", Some("tsx")));
    assert_eq!(cards::language("LICENSE"), (strings::PLAIN_TEXT, None));
    assert_eq!(
        cards::language("notes.unknown"),
        (strings::PLAIN_TEXT, None)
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
        let tree = panel::panel(&pr, Some(PR_DIFF), &repo(), "385");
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
    assert_eq!(trees.len(), 3, "loading, header, full");
    assert!(has_skeleton(&trees[0]));
    assert_no_text(&trees[0], PR_TITLE);
    assert_text(&trees[1], &format!("#385 {PR_TITLE}"));
    assert!(has_skeleton(&trees[1]), "Files and Checks are skeletons");
    assert!(!has_diff(&trees[1]));
    assert!(has_diff(&trees[2]));
    assert!(!has_skeleton(&trees[2]));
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
        if if_none_match(request).is_some() {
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
        assert_text(&tree, strings::FILES_NOT_LOADED);
        assert_text(&tree, strings::CHECKS_NOT_LOADED);
        assert_no_text(&tree, strings::NO_CHECKS);
        assert!(has_diff(&tree), "the diff still shows");
        assert!(!has_skeleton(&tree));
        assert_text(&tree, &format!("#385 {PR_TITLE}"));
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
            .contains(&(strings::REFRESH_FAILED.to_string(), ToastKind::Error))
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
