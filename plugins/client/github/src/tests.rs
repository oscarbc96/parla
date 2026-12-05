use std::cell::RefCell;
use std::rc::Rc;

use parla_client_plugin_sdk::Error;
use parla_client_plugin_sdk::host::exec::ExecOutput;
use parla_client_plugin_sdk::host::settings::SettingValue;
use parla_client_plugin_sdk::host::ui::ToastKind;
use parla_client_plugin_sdk::renderer::Rendered;
use parla_client_plugin_sdk::testing::{FakeHost, Invocation, UiCall};
use parla_client_plugin_sdk::types::Context;
use parla_client_plugin_sdk::view::{
    self, ButtonLook, Event, FieldValue, IndexEvent, NodeKind, SubmitEvent, Tone, ViewTree,
};

use super::*;
use crate::gh::{Failure, Review};
use crate::target::{Repo, Target};

const MANIFEST: &str = include_str!("../plugin.toml");
const PR: &str = include_str!("../tests/fixtures/pr.json");
const PR_MERGED: &str = include_str!("../tests/fixtures/pr-merged.json");
const PR_PANEL: &str = include_str!("../tests/fixtures/pr-panel.json");
const PR_DIFF: &str = include_str!("../tests/fixtures/pr.diff");
const ISSUE: &str = include_str!("../tests/fixtures/issue.json");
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

type Calls = Rc<RefCell<Vec<Vec<String>>>>;

fn host() -> FakeHost {
    let fake = FakeHost::from_manifest(MANIFEST);
    fake.set_now(time::parse(NOW).unwrap());
    fake.add_view(VIEW);
    fake
}

fn ok(stdout: impl AsRef<[u8]>) -> Result<ExecOutput, Error> {
    Ok(ExecOutput {
        exit_code: 0,
        stdout: stdout.as_ref().to_vec(),
        stderr: Vec::new(),
    })
}

fn exit(code: i32, stderr: &str) -> Result<ExecOutput, Error> {
    Ok(ExecOutput {
        exit_code: code,
        stdout: Vec::new(),
        stderr: stderr.as_bytes().to_vec(),
    })
}

/// A 212-line synthetic source file: line N is `// line N`.
fn source_file() -> String {
    (1..=212).map(|i| format!("// line {i}\n")).collect()
}

/// What a signed-in `gh` prints for the fixtures.
fn gh_ok(args: &[String]) -> Result<ExecOutput, Error> {
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    match args.as_slice() {
        ["pr", "view", _, "-R", _, "--json", fields] if fields.contains("files") => ok(PR_PANEL),
        ["pr", "view", ..] => ok(PR),
        ["pr", "diff", ..] => ok(PR_DIFF),
        ["issue", "view", ..] => ok(ISSUE),
        ["api", path] if path.ends_with("/jobs") => ok(JOBS),
        ["api", path] if path.contains("/actions/runs/") => ok(RUN),
        ["api", path] if path.contains("/commits/") => ok(COMMIT),
        ["api", path] if path.starts_with("gists/") => ok(GIST),
        ["api", "-X", "GET", ..] => ok(source_file()),
        ["auth", "status"] => ok(""),
        other => panic!("unexpected gh arguments: {other:?}"),
    }
}

/// Installs `respond` as `gh` and returns the list of argument lists run.
fn on_gh(
    fake: &FakeHost,
    respond: impl Fn(&[String]) -> Result<ExecOutput, Error> + 'static,
) -> Calls {
    let calls: Calls = Rc::default();
    let seen = calls.clone();
    fake.on_exec(move |program, args| {
        assert_eq!(program, "gh");
        seen.borrow_mut().push(args.to_vec());
        respond(args)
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
            NodeKind::Tree(entries) => out.extend(entries.iter().map(|e| e.label.clone())),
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

fn args(list: &[&str]) -> Vec<String> {
    list.iter().map(|a| a.to_string()).collect()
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

fn repo() -> Repo {
    Repo {
        owner: "northwind".into(),
        name: "parla".into(),
    }
}

// The manifest.

fn manifest() -> toml::Table {
    MANIFEST.parse().expect("plugin.toml is not valid TOML")
}

/// The read shapes (`allow`).
fn shapes() -> Vec<Vec<String>> {
    shape_list("allow")
}

/// The write shapes (`write`).
fn write_shapes() -> Vec<Vec<String>> {
    shape_list("write")
}

fn shape_list(list: &str) -> Vec<Vec<String>> {
    let manifest = manifest();
    let rules = manifest["capabilities"]["exec"].as_array().unwrap();
    assert_eq!(rules.len(), 1);
    assert_eq!(rules[0]["program"].as_str(), Some("gh"));
    rules[0][list]
        .as_array()
        .unwrap()
        .iter()
        .map(|shape| {
            shape
                .as_array()
                .unwrap()
                .iter()
                .map(|a| a.as_str().unwrap().to_string())
                .collect()
        })
        .collect()
}

fn glob(pattern: &str, text: &str) -> bool {
    match pattern.split_once('*') {
        None => pattern == text,
        Some((head, tail)) => text.strip_prefix(head).is_some_and(|rest| {
            (0..=rest.len())
                .filter(|i| rest.is_char_boundary(*i))
                .any(|i| glob(tail, &rest[i..]))
        }),
    }
}

/// The host's rule (spec 7.4): a literal equals its argument; a `*` stays
/// inside one argument and never matches a leading `-` or one of the
/// forbidden tokens.
fn element_matches(pattern: &str, arg: &str) -> bool {
    if !pattern.contains('*') {
        return pattern == arg;
    }
    !arg.starts_with('-')
        && !["..", "?", "#", "://", "%"]
            .iter()
            .any(|t| arg.contains(t) && !pattern.contains(t))
        && glob(pattern, arg)
}

/// The host's rule for a write shape: `--flag=**` takes any text of 1 to
/// 65,536 bytes without NUL; every other element follows the read rule.
fn write_element_matches(pattern: &str, arg: &str) -> bool {
    match pattern.strip_suffix("**") {
        Some(prefix) => arg
            .strip_prefix(prefix)
            .is_some_and(|text| !text.is_empty() && text.len() <= 65_536 && !text.contains('\0')),
        None => element_matches(pattern, arg),
    }
}

fn matches_a_write_shape(args: &[String]) -> bool {
    write_shapes().iter().any(|shape| {
        shape.len() == args.len()
            && shape
                .iter()
                .zip(args)
                .all(|(p, a)| write_element_matches(p, a))
    })
}

fn matches_a_shape(args: &[String]) -> bool {
    shapes().iter().any(|shape| {
        shape.len() == args.len() && shape.iter().zip(args).all(|(p, a)| element_matches(p, a))
    })
}

#[track_caller]
fn assert_all_allowed(calls: &Calls) {
    for call in calls.borrow().iter() {
        assert!(matches_a_shape(call), "{call:?} matches no manifest shape");
    }
}

#[test]
fn manifest_declares_five_writes_apart_from_the_reads() {
    let writes = write_shapes();
    let spelled: Vec<String> = writes.iter().map(|shape| shape.join(" ")).collect();
    assert_eq!(
        spelled,
        [
            "pr comment * -R * --body=**",
            "pr review * -R * --approve",
            "pr review * -R * --approve --body=**",
            "pr review * -R * --request-changes --body=**",
            "issue create -R * --title=** --body=**",
        ]
    );
    // Free text is only ever the value of `--body=` or `--title=`, and no
    // read shape has it.
    for shape in &writes {
        for element in shape.iter().filter(|e| e.contains("**")) {
            assert!(
                element == "--body=**" || element == "--title=**",
                "{shape:?}"
            );
        }
    }
    assert!(shapes().iter().flatten().all(|e| !e.contains("**")));
    assert!(manifest()["description"].as_str().unwrap().ends_with(
        "Can comment on and review pull requests, and create an issue from a \
                 message, when you ask."
    ));
}

#[test]
fn manifest_allow_shapes_are_only_reads() {
    let manifest = manifest();
    assert_eq!(manifest["id"].as_str(), Some("github"));
    assert_eq!(manifest["name"].as_str(), Some("GitHub"));
    let caps = manifest["capabilities"].as_table().unwrap();
    assert!(caps["network"].as_array().unwrap().is_empty());
    assert_eq!(caps["panel"].as_bool(), Some(true));
    assert_eq!(caps["clipboard_write"].as_bool(), Some(true));
    assert!(!caps.contains_key("workspace_read") && !caps.contains_key("workspace_write"));
    assert!(manifest.get("message_actions").is_none());

    for shape in shapes() {
        let has = |flag: &str| shape.iter().any(|a| a == flag);
        assert!(
            ["pr", "issue", "api", "auth"].contains(&shape[0].as_str()),
            "{shape:?}"
        );
        if shape[0] == "pr" {
            assert!(["view", "diff"].contains(&shape[1].as_str()), "{shape:?}");
        }
        if shape[0] == "issue" {
            assert_eq!(shape[1], "view");
        }
        for flag in [
            "--method",
            "-F",
            "--field",
            "--raw-field",
            "--input",
            "--web",
            "-w",
        ] {
            assert!(!has(flag), "{shape:?} has {flag}");
        }
        // A flag is always a literal.
        assert!(
            shape
                .iter()
                .all(|a| !(a.starts_with('-') && a.contains('*'))),
            "{shape:?}"
        );
        if let Some(i) = shape.iter().position(|a| a == "-X") {
            assert_eq!(shape[i + 1], "GET", "{shape:?}");
        }
        if has("-f") {
            assert!(has("-X"), "{shape:?} has a field without an explicit GET");
        }
    }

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
    assert_eq!(manifest["panels"][0]["id"].as_str(), Some("pr"));
    let keys: Vec<&str> = manifest["settings"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| s["key"].as_str().unwrap())
        .collect();
    assert_eq!(keys, ["auto_expand", "show_code", "max_lines"]);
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
        (
            "https://gist.github.com/0a1b2c3d4e5f60718293a4b5c6d7e8f9".into(),
            Target::Gist {
                owner: None,
                id: "0a1b2c3d4e5f60718293a4b5c6d7e8f9".into(),
            },
        ),
    ];
    for (url, want) in cases {
        let got = target::parse(&url);
        assert_eq!(got.as_ref(), Some(&want), "{url}");
        // The rebuilt link parses to the same target.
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
        "https://evil.example/github.com/northwind/parla/pull/385",
        "https://user@github.com/northwind/parla/pull/385",
        "https://github.com:8443/northwind/parla/pull/385",
        "https://www.github.com/northwind/parla/pull/385",
        "https://github.com/northwind/parla",
        "https://github.com/northwind/parla/pulls",
        "https://github.com/northwind/parla/pull/385/files",
        "https://github.com/northwind/parla/wiki/Home",
        // Numbers are digits only.
        "https://github.com/northwind/parla/pull/abc",
        "https://github.com/northwind/parla/pull/385x",
        "https://github.com/northwind/parla/pull/-1",
        "https://github.com/northwind/parla/pull/--web",
        "https://github.com/northwind/parla/pull/0385",
        "https://github.com/northwind/parla/issues/1;rm",
        "https://github.com/northwind/parla/issues/1 2",
        "https://github.com/northwind/parla/actions/runs/latest",
        // Owners and repositories never look like a flag or a path step.
        "https://github.com/northwind/-R/pull/1",
        "https://github.com/-R/parla/pull/1",
        "https://github.com/--repo/parla/issues/1",
        "https://github.com/../parla/pull/1",
        "https://github.com/northwind/../pull/1",
        "https://github.com/northwind/.git/pull/1",
        "https://github.com/northwind/par..la/pull/1",
        "https://github.com/%2e%2e/parla/pull/1",
        "https://github.com/northwind/%2e%2e/pull/1",
        "https://github.com/northwind/par%20la/pull/1",
        "https://github.com/north wind/parla/pull/1",
        "https://github.com/northwind/par$la/pull/1",
        "https://github.com/northwind//pull/1",
        // Shas are hex, 7 to 40.
        "https://github.com/northwind/parla/commit/c41e9b",
        "https://github.com/northwind/parla/commit/zzzzzzz",
        "https://github.com/northwind/parla/commit/c41e9b2..main",
        "https://github.com/northwind/parla/commit/c41e9b2f0a1b2c3d4e5f60718293a4b5c6d7e8f9a",
        // Refs and paths carry no `..`, escapes, queries or flags.
        "https://github.com/northwind/parla/blob/main",
        "https://github.com/northwind/parla/blob/main/../../user",
        "https://github.com/northwind/parla/blob/main/src/../../../user",
        "https://github.com/northwind/parla/blob/main/src/a..b.rs",
        "https://github.com/northwind/parla/blob/main/src/%2e%2e/secret",
        "https://github.com/northwind/parla/blob/../src/lib.rs",
        "https://github.com/northwind/parla/blob/-X/src/lib.rs",
        "https://github.com/northwind/parla/blob/main/src/a&b.rs",
        "https://github.com/northwind/parla/blob/main/./lib.rs",
        "https://gist.github.com/mvidal/not-hex",
        "https://gist.github.com/-X/0a1b2c",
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
    let calls = on_gh(&fake, gh_ok);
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

#[test]
fn an_unknown_renderer_is_not_found() {
    let _fake = host();
    let context = Context {
        workspace: None,
        conversation: None,
        thread: None,
        message: None,
    };
    let got = GithubPreviewer::render(VIEW.into(), "other".into(), PR_URL.into(), context);
    assert_eq!(got.err(), Some(Error::NotFound));
}

// Cards.

#[test]
fn pull_request_card() {
    let fake = host();
    let calls = on_gh(&fake, gh_ok);
    let rendered = render_in(&fake, PR_URL);
    let tree = &rendered.tree;

    assert_eq!(
        *calls.borrow(),
        [args(&[
            "pr",
            "view",
            "385",
            "-R",
            "northwind/parla",
            "--json",
            "number,title,state,isDraft,author,baseRefName,headRefName,commits,additions,\
             deletions,changedFiles,labels,reviewDecision,statusCheckRollup,url",
        ])]
    );
    assert_all_allowed(&calls);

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
            ("Review required".to_string(), Tone::Warning),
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
    let primary = tree.nodes.iter().find_map(|n| match &n.kind {
        NodeKind::Button(b) if b.label == "Open PR panel" => Some(b.look),
        _ => None,
    });
    assert_eq!(primary, Some(view::ButtonLook::Primary));
    assert_eq!(rendered.cache_seconds, 60);
    // Nothing asks for a refresh or touches the view while rendering.
    assert!(fake.ui_calls().is_empty());
}

#[test]
fn merged_pull_request_card() {
    let fake = host();
    on_gh(&fake, |_| ok(PR_MERGED));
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
        ("OPEN", true, "Draft", Tone::Muted),
        ("CLOSED", false, "Closed", Tone::Danger),
        ("CLOSED", true, "Closed", Tone::Danger),
    ] {
        let fake = host();
        let mut pr: serde_json::Value = serde_json::from_str(PR).unwrap();
        pr["state"] = state.into();
        pr["isDraft"] = draft.into();
        pr["reviewDecision"] = "CHANGES_REQUESTED".into();
        let body = pr.to_string();
        on_gh(&fake, move |_| ok(&body));
        let rendered = render_in(&fake, PR_URL);
        let badges = badges(&rendered.tree);
        assert_eq!(badges[0], (badge.to_string(), tone));
        assert!(badges.contains(&("Changes requested".to_string(), Tone::Danger)));
    }
}

#[test]
fn issue_card() {
    let fake = host();
    let calls = on_gh(&fake, gh_ok);
    let rendered = render_in(&fake, ISSUE_URL);
    let tree = &rendered.tree;
    assert_eq!(
        *calls.borrow(),
        [args(&[
            "issue",
            "view",
            "391",
            "-R",
            "northwind/parla",
            "--json",
            "number,title,state,author,createdAt,comments,assignees,labels,url",
        ])]
    );
    assert_all_allowed(&calls);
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
    issue["state"] = "CLOSED".into();
    issue["assignees"] = serde_json::json!([]);
    issue["author"] = serde_json::Value::Null;
    issue["createdAt"] = "2026-08-02T10:00:00Z".into();
    let body = issue.to_string();
    on_gh(&fake, move |_| ok(&body));
    let rendered = render_in(&fake, ISSUE_URL);
    assert_text(&rendered.tree, "opened on 2026-08-02 by ghost · 3 comments");
    assert_eq!(badges(&rendered.tree), [("Closed".to_string(), Tone::Info)]);
    assert_eq!(rendered.cache_seconds, 600);
}

#[test]
fn commit_card() {
    let fake = host();
    let calls = on_gh(&fake, gh_ok);
    let rendered = render_in(&fake, COMMIT_URL);
    let tree = &rendered.tree;
    assert_eq!(
        *calls.borrow(),
        [args(&["api", "repos/northwind/parla/commits/c41e9b2"])]
    );
    assert_all_allowed(&calls);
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
    let calls = on_gh(&fake, move |args| {
        let jobs = args[1].ends_with("/jobs");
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
        *calls.borrow(),
        [
            args(&["api", "repos/northwind/parla/actions/runs/7700002048"]),
            args(&["api", "repos/northwind/parla/actions/runs/7700002048/jobs"]),
        ]
    );
    assert_all_allowed(&calls);
    assert_text(tree, "Actions · ci.yml · run #2048");
    assert_text(tree, "· 3m 12s on fix/focus-ring");
    assert_text(tree, "build");
    assert_text(tree, "1m 04s");
    assert_text(tree, "test");
    assert_text(tree, "running");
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

    // The timer comes due while the run is still going: update, ask again.
    assert!(fake.fire_refresh(VIEW));
    fake.advance(15_000);
    GithubPreviewer::view_event(VIEW.into(), Event::Refresh).unwrap();
    assert_text(&last_update(&fake, VIEW), "· 3m 27s on fix/focus-ring");
    assert!(fake.fire_refresh(VIEW), "a second refresh was requested");

    // Then the run finishes: update once more and stop asking.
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
    assert_text(&tree, "3m 14s");
    assert!(
        !fake.fire_refresh(VIEW),
        "a finished run asks for no refresh"
    );
    assert_all_allowed(&calls);

    // A refresh for a view the instance does not know does nothing.
    let before = calls.borrow().len();
    GithubPreviewer::view_event(VIEW.into(), Event::Refresh).unwrap();
    GithubPreviewer::view_event("unknown".into(), Event::Refresh).unwrap();
    assert_eq!(calls.borrow().len(), before);
}

#[test]
fn finished_workflow_card_is_cached_longer() {
    let fake = host();
    on_gh(&fake, |args| {
        if args[1].ends_with("/jobs") {
            exit(1, "gh: Server Error (HTTP 500)")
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
    let calls = on_gh(&fake, gh_ok);
    let rendered = render_in(&fake, &format!("{BLOB_URL}#L40-L58"));
    let tree = &rendered.tree;
    assert_eq!(
        *calls.borrow(),
        [args(&[
            "api",
            "-X",
            "GET",
            "-H",
            "Accept: application/vnd.github.raw+json",
            "repos/northwind/parla/contents/crates/themes/src/theme.rs",
            "-f",
            "ref=main",
        ])]
    );
    assert_all_allowed(&calls);
    assert_text(tree, "crates/themes/src/theme.rs · L40\u{2013}58");
    let code = code_blocks(tree);
    assert_eq!(code.len(), 1);
    let lines: Vec<&str> = code[0].text.lines().collect();
    assert_eq!(lines.len(), 19);
    assert_eq!(lines[0], "40  // line 40");
    assert_eq!(lines[18], "58  // line 58");
    assert_eq!(code[0].language.as_deref(), Some("rust"));
    assert_eq!(code[0].highlight, Some((1, 19)));
    // The real line numbers are in the text: a code node counts from 1.
    assert!(!code[0].line_numbers);
    assert_text(tree, "Rust · 19 / 212 lines");
    assert!(buttons(tree).is_empty());
    assert_eq!(rendered.cache_seconds, 60);
}

#[test]
fn blob_card_without_lines_shows_the_first_ones() {
    let fake = host();
    on_gh(&fake, gh_ok);
    let rendered = render_in(&fake, BLOB_URL);
    let code = code_blocks(&rendered.tree);
    let lines: Vec<&str> = code[0].text.lines().collect();
    assert_eq!(lines.len(), 40);
    assert_eq!(lines[0], "// line 1");
    assert!(code[0].line_numbers);
    assert_eq!(code[0].highlight, None);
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
fn blob_at_a_sha_is_cached_longer() {
    let fake = host();
    let calls = on_gh(&fake, gh_ok);
    let sha = "c41e9b2f0a1b2c3d4e5f60718293a4b5c6d7e8f9";
    let url = format!("https://github.com/northwind/parla/blob/{sha}/Cargo.toml#L3");
    let rendered = render_in(&fake, &url);
    assert_eq!(calls.borrow()[0][7], format!("ref={sha}"));
    assert_all_allowed(&calls);
    assert_eq!(rendered.cache_seconds, 600);
    assert_text(&rendered.tree, "Cargo.toml · L3");
    assert_text(&rendered.tree, "TOML · 1 / 212 lines");
    assert_eq!(code_blocks(&rendered.tree)[0].text, "3  // line 3");
}

#[test]
fn max_lines_and_show_more() {
    let fake = host();
    fake.set_setting("max_lines", SettingValue::Number(5.0));
    let calls = on_gh(&fake, gh_ok);
    let url = format!("{BLOB_URL}#L40-L58");
    let rendered = render_in(&fake, &url);
    let code = code_blocks(&rendered.tree);
    assert_eq!(code[0].text.lines().count(), 5);
    assert_eq!(code[0].highlight, Some((1, 5)));
    assert_text(&rendered.tree, "Rust · 5 / 212 lines");
    let more = format!("more|10|{url}");
    assert_eq!(
        buttons(&rendered.tree),
        [(more.clone(), "Show 5 more lines".to_string())]
    );

    click(&fake, VIEW, &more).unwrap();
    let tree = last_update(&fake, VIEW);
    view::validate(&tree).unwrap();
    let code = code_blocks(&tree);
    assert_eq!(code[0].text.lines().count(), 10);
    assert_eq!(code[0].text.lines().last(), Some("49  // line 49"));
    assert_eq!(
        buttons(&tree),
        [(format!("more|15|{url}"), "Show 5 more lines".to_string())]
    );

    // The last step shows what is left and offers no more.
    click(&fake, VIEW, &format!("more|15|{url}")).unwrap();
    let tree = last_update(&fake, VIEW);
    assert_eq!(
        buttons(&tree),
        [(format!("more|20|{url}"), "Show 4 more lines".to_string())]
    );
    click(&fake, VIEW, &format!("more|20|{url}")).unwrap();
    let tree = last_update(&fake, VIEW);
    assert_eq!(code_blocks(&tree)[0].text.lines().count(), 19);
    assert!(buttons(&tree).is_empty());
    assert_text(&tree, "Rust · 19 / 212 lines");
    assert_eq!(calls.borrow().len(), 4);
    assert_all_allowed(&calls);
}

#[test]
fn a_huge_show_more_is_capped() {
    let fake = host();
    on_gh(&fake, |_| {
        ok((1..=5000).map(|i| format!("{i}\n")).collect::<String>())
    });
    click(&fake, VIEW, &format!("more|9999|{BLOB_URL}")).unwrap();
    let tree = last_update(&fake, VIEW);
    view::validate(&tree).unwrap();
    assert_eq!(code_blocks(&tree)[0].text.lines().count(), 400);
    assert!(buttons(&tree).is_empty());
    // More digits than any real limit is not an id the plugin made.
    click(&fake, VIEW, &format!("more|99999|{BLOB_URL}")).unwrap();
    assert_eq!(fake.ui_calls().len(), 1);
}

#[test]
fn binary_and_empty_files() {
    let fake = host();
    on_gh(&fake, |_| ok([0x89, b'P', b'N', b'G', 0, 0xff, 0xfe]));
    let rendered = render_in(&fake, BLOB_URL);
    assert_text(&rendered.tree, "Binary file not shown");
    assert!(code_blocks(&rendered.tree).is_empty());

    on_gh(&fake, |_| ok(""));
    let rendered = render_in(&fake, BLOB_URL);
    assert_text(&rendered.tree, "Empty file");

    // Lines past the end fall back to the start of the file.
    on_gh(&fake, |_| ok("one\ntwo\n"));
    let rendered = render_in(&fake, &format!("{BLOB_URL}#L40-L58"));
    assert_text(
        &rendered.tree,
        "The linked lines are past the end of this file",
    );
    assert_eq!(code_blocks(&rendered.tree)[0].text, "one\ntwo");
}

#[test]
fn show_code_off_runs_nothing_for_a_blob() {
    let fake = host();
    fake.set_setting("show_code", SettingValue::Toggle(false));
    let calls = on_gh(&fake, gh_ok);
    let rendered = render_in(&fake, &format!("{BLOB_URL}#L40-L58"));
    assert!(calls.borrow().is_empty());
    assert_text(&rendered.tree, "crates/themes/src/theme.rs · L40\u{2013}58");
    assert_text(
        &rendered.tree,
        "Code previews are turned off in this plugin's settings",
    );
    assert!(code_blocks(&rendered.tree).is_empty());

    // A gist still shows what it is, without the code.
    let rendered = render_in(&fake, GIST_URL);
    assert_text(&rendered.tree, "Contrast check for theme tokens");
    assert!(code_blocks(&rendered.tree).is_empty());
    assert_eq!(calls.borrow().len(), 1);
}

#[test]
fn gist_card() {
    let fake = host();
    let calls = on_gh(&fake, gh_ok);
    let rendered = render_in(&fake, GIST_URL);
    let tree = &rendered.tree;
    assert_eq!(
        *calls.borrow(),
        [args(&["api", "gists/0a1b2c3d4e5f60718293a4b5c6d7e8f9"])]
    );
    assert_all_allowed(&calls);
    assert_text(tree, "Gist by mvidal");
    assert_text(tree, "Contrast check for theme tokens");
    assert_text(tree, "contrast.py");
    assert_text(tree, "notes.md");
    let code = code_blocks(tree);
    assert_eq!(code.len(), 1);
    assert_eq!(code[0].language.as_deref(), Some("python"));
    assert_eq!(code[0].text.lines().count(), 40);
    assert!(code[0].line_numbers);
    assert_text(tree, "Python · 40 / 60 lines");
    assert_eq!(
        buttons(tree),
        [(
            format!("more|80|{GIST_URL}"),
            "Show 20 more lines".to_string()
        )]
    );
    click(&fake, VIEW, &format!("more|80|{GIST_URL}")).unwrap();
    let tree = last_update(&fake, VIEW);
    assert_eq!(code_blocks(&tree)[0].text.lines().count(), 60);
    assert!(buttons(&tree).is_empty());
}

// Failures.

#[test]
fn not_signed_in_card_copy_and_retry() {
    let fake = host();
    let signed_in = Rc::new(RefCell::new(false));
    let state = signed_in.clone();
    let calls = on_gh(&fake, move |args| {
        if *state.borrow() {
            gh_ok(args)
        } else {
            exit(
                4,
                "To get started with GitHub CLI, please run:  gh auth login\n\
                 Alternatively, populate the GH_TOKEN environment variable with a GitHub API authentication token.\n",
            )
        }
    });
    let rendered = render_in(&fake, PR_URL);
    let tree = &rendered.tree;
    assert_text(tree, "gh is not signed in");
    assert_text(
        tree,
        "Previews use your local GitHub CLI. Parla never stores a GitHub token.",
    );
    assert_eq!(code_blocks(tree)[0].text, "gh auth login");
    assert_eq!(
        buttons(tree),
        [
            ("copy-login".to_string(), "Copy".to_string()),
            (format!("retry|{PR_URL}"), "Retry".to_string()),
        ]
    );
    let warning = tree
        .nodes
        .iter()
        .any(|n| matches!(&n.kind, NodeKind::Callout(c) if c.tone == Tone::Warning));
    assert!(warning);
    assert_eq!(rendered.cache_seconds, 30);
    assert_eq!(calls.borrow().len(), 1, "the exit code was enough");

    click(&fake, VIEW, "copy-login").unwrap();
    assert_eq!(
        fake.ui_calls(),
        [UiCall::Copy {
            text: "gh auth login".into()
        }]
    );

    // Still signed out: the same card again.
    click(&fake, VIEW, &format!("retry|{PR_URL}")).unwrap();
    assert_text(&last_update(&fake, VIEW), "gh is not signed in");

    *signed_in.borrow_mut() = true;
    click(&fake, VIEW, &format!("retry|{PR_URL}")).unwrap();
    let tree = last_update(&fake, VIEW);
    view::validate(&tree).unwrap();
    assert_text(&tree, "jweber wants to merge 1 commit into main");
    assert_all_allowed(&calls);
}

#[test]
fn not_signed_in_is_told_from_the_message_or_auth_status() {
    for stderr in [
        "You are not logged into any GitHub hosts. Run gh auth login to authenticate.",
        "gh: Bad credentials (HTTP 401)",
        "HTTP 401: Bad credentials (https://api.github.com/graphql)",
    ] {
        let fake = host();
        let calls = on_gh(&fake, move |_| exit(1, stderr));
        let rendered = render_in(&fake, ISSUE_URL);
        assert_text(&rendered.tree, "gh is not signed in");
        assert_eq!(calls.borrow().len(), 1, "{stderr}");
    }

    // A failure that says nothing clear: ask `gh auth status`.
    let fake = host();
    let calls = on_gh(&fake, |args| {
        if args[0] == "auth" {
            exit(
                1,
                "X Failed to log in to github.com account mvidal (keyring)",
            )
        } else {
            exit(1, "error connecting to api.github.com")
        }
    });
    let rendered = render_in(&fake, COMMIT_URL);
    assert_text(&rendered.tree, "gh is not signed in");
    assert_eq!(calls.borrow()[1], args(&["auth", "status"]));
    assert_all_allowed(&calls);

    // Signed in after all: a plain failure with the exit code, no stderr.
    let fake = host();
    on_gh(&fake, |args| {
        if args[0] == "auth" {
            ok("")
        } else {
            exit(
                1,
                "error connecting to api.github.com: secret-looking detail",
            )
        }
    });
    let rendered = render_in(&fake, COMMIT_URL);
    assert_text(&rendered.tree, "Could not load this preview");
    assert_text(&rendered.tree, "gh exited with code 1");
    assert_no_text(&rendered.tree, "secret-looking");
    assert_eq!(
        buttons(&rendered.tree),
        [(
            "retry|https://github.com/northwind/parla/commit/c41e9b2".to_string(),
            "Retry".to_string()
        )]
    );
}

#[test]
fn gh_missing_card() {
    for error in [
        Error::Denied("exec: gh".into()),
        Error::NotFound,
        Error::Failed("program missing".into()),
    ] {
        let fake = host();
        let calls = on_gh(&fake, move |_| Err(error.clone()));
        let rendered = render_in(&fake, PR_URL);
        assert_text(&rendered.tree, "gh was not found");
        assert_text(
            &rendered.tree,
            "The GitHub CLI was not found or has moved. You can set its path in \
             Settings > Plugins > GitHub.",
        );
        assert_eq!(
            buttons(&rendered.tree),
            [(format!("retry|{PR_URL}"), "Retry".to_string())]
        );
        assert_eq!(calls.borrow().len(), 1);
        assert_eq!(rendered.cache_seconds, 30);
    }
}

#[test]
fn rate_limit_card() {
    let fake = host();
    on_gh(&fake, |_| {
        Err(Error::Limit("exec: 30 runs per minute".into()))
    });
    let rendered = render_in(&fake, PR_URL);
    assert_text(&rendered.tree, "Too many requests, try again in a minute");
    assert_eq!(
        buttons(&rendered.tree),
        [(format!("retry|{PR_URL}"), "Retry".to_string())]
    );

    // GitHub's own limit reads the same.
    on_gh(&fake, |_| {
        exit(
            1,
            "gh: API rate limit exceeded for user ID 1003. (HTTP 403)",
        )
    });
    let rendered = render_in(&fake, COMMIT_URL);
    assert_text(&rendered.tree, "Too many requests, try again in a minute");

    // Too much output is not a rate.
    on_gh(&fake, |_| {
        Err(Error::Limit("exec: stdout over 1 MB".into()))
    });
    let rendered = render_in(&fake, BLOB_URL);
    assert_text(&rendered.tree, "This is too large to preview");
}

#[test]
fn not_found_card() {
    for stderr in [
        "gh: Not Found (HTTP 404)",
        "GraphQL: Could not resolve to a PullRequest with the number of 385. (repository.pullRequest)",
        "GraphQL: Could not resolve to a Repository with the name 'northwind/parla'. (repository)",
    ] {
        let fake = host();
        let calls = on_gh(&fake, move |_| exit(1, stderr));
        let rendered = render_in(&fake, PR_URL);
        assert_text(
            &rendered.tree,
            "Not found, or your gh account cannot see it",
        );
        assert_eq!(calls.borrow().len(), 1, "{stderr}");
    }
}

#[test]
fn unreadable_output_is_a_failure_card() {
    let fake = host();
    on_gh(&fake, |_| ok("not json"));
    let rendered = render_in(&fake, PR_URL);
    assert_text(&rendered.tree, "Could not load this preview");
}

// Settings.

#[test]
fn auto_expand_off_waits_for_a_click() {
    let fake = host();
    fake.set_setting("auto_expand", SettingValue::Toggle(false));
    let calls = on_gh(&fake, gh_ok);
    let cases = [
        (PR_URL, "Pull request northwind/parla#385"),
        (ISSUE_URL, "Issue northwind/parla#391"),
        (COMMIT_URL, "Commit northwind/parla@c41e9b2"),
        (RUN_URL, "Workflow run northwind/parla#7700002048"),
        (BLOB_URL, "File northwind/parla: crates/themes/src/theme.rs"),
        (GIST_URL, "Gist 0a1b2c3"),
    ];
    for (url, line) in cases {
        let rendered = render_in(&fake, url);
        assert_eq!(rendered.tree.nodes.len(), 3, "{url}");
        assert_text(&rendered.tree, line);
        assert_eq!(
            buttons(&rendered.tree),
            [(format!("preview|{url}"), "Preview".to_string())]
        );
    }
    assert!(calls.borrow().is_empty());
    assert!(fake.ui_calls().is_empty());

    click(&fake, VIEW, &format!("preview|{PR_URL}")).unwrap();
    assert_eq!(calls.borrow().len(), 1);
    let tree = last_update(&fake, VIEW);
    view::validate(&tree).unwrap();
    assert_text(&tree, "jweber wants to merge 1 commit into main");
    assert_all_allowed(&calls);
}

// Clicks.

#[test]
fn clicks_need_no_earlier_render() {
    // A fresh host and a fresh instance: nothing was rendered here.
    let fake = host();
    let calls = on_gh(&fake, gh_ok);

    click(&fake, VIEW, "copy-checkout|385").unwrap();
    click(&fake, VIEW, &format!("open|{PR_URL}")).unwrap();
    click(&fake, VIEW, &format!("browse|{PR_URL}")).unwrap();
    click(&fake, VIEW, &format!("open|{BLOB_URL}#L40-L58")).unwrap();
    assert_eq!(
        fake.ui_calls(),
        [
            UiCall::Copy {
                text: "gh pr checkout 385".into()
            },
            UiCall::OpenUrl { url: PR_URL.into() },
            UiCall::OpenUrl { url: PR_URL.into() },
            UiCall::OpenUrl {
                url: format!("{BLOB_URL}#L40-L58")
            },
        ]
    );
    assert!(calls.borrow().is_empty());

    click(&fake, VIEW, &format!("retry|{ISSUE_URL}")).unwrap();
    assert_text(
        &last_update(&fake, VIEW),
        "Focus ring fails 3:1 on the orange accent in dark mode",
    );
    assert_all_allowed(&calls);
}

#[test]
fn unknown_and_tampered_ids_do_nothing() {
    let fake = host();
    let calls = on_gh(&fake, gh_ok);
    for id in [
        "",
        "files",
        "nonsense",
        "open",
        "open|",
        "open|https://evil.example/northwind/parla/pull/1",
        "open|http://github.com.evil.example/a/b/pull/1",
        "open|javascript:alert(1)",
        "open|https://github.com/northwind/parla",
        "reply|https://example.com/",
        "copy-checkout|",
        "copy-checkout|385; rm -rf ~",
        "copy-checkout|385 --force",
        "copy-checkout|-1",
        "open-panel|northwind/parla",
        "open-panel|northwind/parla|abc",
        "open-panel|-R/parla|1",
        "open-panel|northwind/..|1",
        "open-panel|northwind|parla|1",
        "open-panel|northwind/parla|1|2",
        "refresh-panel|northwind/parla|--web",
        "retry|https://github.com/northwind/-R/pull/1",
        "retry|https://github.com/northwind/parla/blob/main/../x",
        "preview|file:///etc/passwd",
        "more|x|https://github.com/northwind/parla/blob/main/a.rs",
        "more|-5|https://github.com/northwind/parla/blob/main/a.rs",
        "more|10|https://github.com/northwind/parla/pull/385",
        "more|10",
        "ask-approve|northwind/parla",
        "ask-approve|northwind/parla|abc",
        "ask-approve|-R/parla|385",
        "ask-request-changes|northwind/..|385",
        "ask-merge|northwind/parla|385",
        "cancel-review|northwind/parla|--web",
        "post-reply|northwind/parla|385|x",
        // A form id is no button: a click on one posts nothing.
        "post-reply|northwind/parla|385",
        "post-approve|northwind/parla|385",
        "post-request-changes|northwind/parla|385",
        "compose-form|northwind/parla|385",
        "compose",
        "body",
        "submit",
        "reply",
        "approve",
        "request-changes",
    ] {
        click(&fake, VIEW, id).unwrap();
        GithubPreviewer::view_event(
            VIEW.into(),
            Event::Tab(IndexEvent {
                node: id.into(),
                index: 1,
            }),
        )
        .unwrap();
    }
    assert!(calls.borrow().is_empty());
    assert!(fake.ui_calls().is_empty());

    // Events the plugin has no use for.
    for event in [Event::Closed, Event::PoppedOut, Event::LoadMore("x".into())] {
        GithubPreviewer::view_event(VIEW.into(), event).unwrap();
    }
    // A click in a view that is gone still succeeds.
    click(&fake, "gone", &format!("retry|{PR_URL}")).unwrap();
    assert!(fake.ui_calls().is_empty());
}

#[test]
fn copy_and_open_only_on_a_user_action() {
    let fake = host();
    fake.set_invocation(Invocation::Background);
    let copy = GithubPreviewer::view_event(VIEW.into(), Event::Click("copy-login".into()));
    assert!(matches!(copy, Err(Error::Denied(_))));
    let open = GithubPreviewer::view_event(VIEW.into(), Event::Click(format!("open|{PR_URL}")));
    assert!(matches!(open, Err(Error::Denied(_))));
    assert!(fake.ui_calls().is_empty());
}

// The panel.

fn opened_panel(fake: &FakeHost) -> (String, ViewTree) {
    fake.ui_calls()
        .iter()
        .find_map(|call| match call {
            UiCall::OpenPanel { panel, view, tree } => {
                assert_eq!(panel, "pr");
                Some((view.clone(), tree.clone()))
            }
            _ => None,
        })
        .expect("no panel was opened")
}

fn tab_labels(tree: &ViewTree) -> (String, Vec<String>) {
    tree.nodes
        .iter()
        .find_map(|n| match &n.kind {
            NodeKind::Tabs(labels) => Some((n.id.clone().unwrap(), labels.clone())),
            _ => None,
        })
        .expect("no tabs")
}

fn diffs(tree: &ViewTree) -> Vec<&view::DiffBlock> {
    tree.nodes
        .iter()
        .filter_map(|n| match &n.kind {
            NodeKind::Diff(d) => Some(d),
            _ => None,
        })
        .collect()
}

#[test]
fn panel_opens_with_four_tabs() {
    let fake = host();
    let calls = on_gh(&fake, gh_ok);
    click(&fake, VIEW, "open-panel|northwind/parla|385").unwrap();

    assert_eq!(
        *calls.borrow(),
        [
            args(&[
                "pr",
                "view",
                "385",
                "-R",
                "northwind/parla",
                "--json",
                "number,title,state,isDraft,author,baseRefName,headRefName,commits,additions,\
                 deletions,changedFiles,labels,reviewDecision,statusCheckRollup,url,\
                 body,files,comments,reviews",
            ]),
            args(&["pr", "diff", "385", "-R", "northwind/parla"]),
        ]
    );
    assert_all_allowed(&calls);

    let (_, tree) = opened_panel(&fake);
    view::validate(&tree).unwrap();
    let (tabs_id, labels) = tab_labels(&tree);
    assert_eq!(tabs_id, "tab|northwind/parla|385");
    assert_eq!(
        labels,
        ["Overview", "Files 14", "Checks 1", "Conversation 3"]
    );

    // Overview.
    assert_text(
        &tree,
        "#385 feat(themes): Parla Light and Parla Dark brand themes as defaults",
    );
    assert_text(&tree, "northwind/parla");
    assert_text(&tree, "jweber wants to merge 1 commit into main");
    // The description is markdown: a paragraph and a list.
    assert_text(
        &tree,
        "Makes Parla Light and Parla Dark the default themes.",
    );
    assert_text(
        &tree,
        "\u{2022} renames Paper\n\u{2022} darkens the focus ring",
    );
    // Files.
    assert_text(&tree, "+142 \u{2212}37 · 14 files · 1 commit");
    assert_text(&tree, "assets/themes  +214 \u{2212}186");
    assert_text(&tree, "parla.json  +214 \u{2212}186");
    assert_text(&tree, "README.md  +2 \u{2212}1");
    assert_text(&tree, "crates/settings/src/model.rs");
    let diffs = diffs(&tree);
    assert_eq!(diffs.len(), 2);
    assert_eq!(diffs[0].hunks[0].header, "@@ -3,8 +3,9 @@ \"themes\": [");
    assert_eq!(diffs[0].hunks[0].lines.len(), 7);
    assert_eq!(
        diffs[0].hunks[0].lines[1],
        view::DiffLine {
            kind: view::DiffLineKind::Removed,
            text: "      \"name\": \"Paper\",".into()
        }
    );
    assert_eq!(diffs[1].hunks[0].lines.len(), 2);
    assert_text(&tree, "docs/design/logo.png");
    assert_text(&tree, "Binary file");
    // Checks: one row per check.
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
    assert_text(&tree, "ci · 1m 04s");
    // Conversation, oldest first.
    let all = texts(&tree);
    let at = |needle: &str| all.iter().position(|t| t == needle).expect(needle);
    assert!(at("commented 1 hour ago") < at("commented 34 minutes ago"));
    assert!(at("commented 34 minutes ago") < at("requested changes 19 minutes ago"));
    assert_text(
        &tree,
        "Darker than the brand orange, but it passes 3:1. Fine by me.",
    );
    assert_text(&tree, "Please update the docs first.");
    assert_text(
        &tree,
        "Posted as you through gh. Parla asks before each post.",
    );
    assert_no_text(&tree, "Read only");
    assert_text(&tree, "via gh pr view 385 · 09:14 UTC");
    let buttons = buttons(&tree);
    assert_eq!(
        buttons,
        [
            (
                "copy-checkout|385".to_string(),
                "gh pr checkout 385".to_string()
            ),
            (format!("open|{PR_URL}"), "Open in browser".to_string()),
            ("reply".to_string(), "Reply".to_string()),
            ("approve".to_string(), "Approve".to_string()),
            ("request-changes".to_string(), "Request changes".to_string()),
            (format!("browse|{PR_URL}"), "Open on GitHub".to_string()),
            (
                "refresh-panel|northwind/parla|385".to_string(),
                "Refresh".to_string()
            ),
        ]
    );
}

#[test]
fn panel_updates_on_refresh_and_reopen_but_not_on_a_tab_change() {
    let fake = host();
    let calls = on_gh(&fake, gh_ok);
    click(&fake, VIEW, "open-panel|northwind/parla|385").unwrap();
    let (panel, _) = opened_panel(&fake);

    // A tab change: the host draws the tab from the tree it has. gh is not
    // run and the view is not touched.
    fake.advance(60_000);
    let (ran, drawn) = (calls.borrow().len(), fake.ui_calls().len());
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
    assert_eq!(calls.borrow().len(), ran, "a tab change ran gh");
    assert_eq!(fake.ui_calls().len(), drawn, "a tab change redrew the view");

    fake.advance(60_000);
    click(&fake, &panel, "refresh-panel|northwind/parla|385").unwrap();
    assert_text(
        &last_update(&fake, &panel),
        "via gh pr view 385 · 09:16 UTC",
    );

    fake.advance(60_000);
    GithubPreviewer::view_event(panel.clone(), Event::Refresh).unwrap();
    assert_text(
        &last_update(&fake, &panel),
        "via gh pr view 385 · 09:17 UTC",
    );

    // Another pull request reuses the open panel instead of a second one.
    click(&fake, VIEW, "open-panel|northwind/parla|77").unwrap();
    assert_text(&last_update(&fake, &panel), "via gh pr view 77 · 09:17 UTC");
    let opened = fake
        .ui_calls()
        .iter()
        .filter(|c| matches!(c, UiCall::OpenPanel { .. }))
        .count();
    assert_eq!(opened, 1);
    assert_eq!(calls.borrow().len(), 8);
    assert_all_allowed(&calls);

    // Once closed, the next click opens it again.
    ui::close(&panel).unwrap();
    GithubPreviewer::view_event(panel.clone(), Event::Closed).unwrap();
    click(&fake, VIEW, "open-panel|northwind/parla|385").unwrap();
    let opened = fake
        .ui_calls()
        .iter()
        .filter(|c| matches!(c, UiCall::OpenPanel { .. }))
        .count();
    assert_eq!(opened, 2);
}

/// The plugin instance may be dropped while the panel stays open. A tab
/// change then still loads nothing, and tells the new instance which view
/// shows the pull request, so the host's `refresh` works again.
#[test]
fn a_tab_change_after_the_instance_was_dropped_restores_refresh() {
    let fake = host();
    let calls = on_gh(&fake, gh_ok);
    click(&fake, VIEW, "open-panel|northwind/parla|385").unwrap();
    let (panel, _) = opened_panel(&fake);
    // What a new instance knows: nothing.
    VIEWS.with(|views| *views = Views::default());
    calls.borrow_mut().clear();

    fake.set_invocation(Invocation::Background);
    GithubPreviewer::view_event(panel.clone(), Event::Refresh).unwrap();
    assert!(calls.borrow().is_empty(), "nothing is known to refresh");

    fake.set_invocation(Invocation::UserAction);
    GithubPreviewer::view_event(
        panel.clone(),
        Event::Tab(IndexEvent {
            node: "tab|northwind/parla|385".into(),
            index: 2,
        }),
    )
    .unwrap();
    assert!(calls.borrow().is_empty());

    fake.advance(60_000);
    fake.set_invocation(Invocation::Background);
    GithubPreviewer::view_event(panel.clone(), Event::Refresh).unwrap();
    assert_eq!(calls.borrow().len(), 2, "pr view and pr diff");
    assert_text(
        &last_update(&fake, &panel),
        "via gh pr view 385 · 09:15 UTC",
    );
    // A tab id that does not pass the checks is not remembered.
    VIEWS.with(|views| *views = Views::default());
    GithubPreviewer::view_event(
        panel.clone(),
        Event::Tab(IndexEvent {
            node: "tab|northwind/..|385".into(),
            index: 1,
        }),
    )
    .unwrap();
    assert!(VIEWS.with(|views| views.panel.is_none()));
}

/// A diff of `files` files, each with one hunk of `lines` changed lines.
fn big_diff(files: usize, lines: usize) -> String {
    let mut out = String::new();
    for f in 0..files {
        out.push_str(&format!(
            "diff --git a/src/file_{f}.rs b/src/file_{f}.rs\nindex 1111111..2222222 100644\n\
             --- a/src/file_{f}.rs\n+++ b/src/file_{f}.rs\n@@ -1,{lines} +1,{lines} @@ fn f{f}()\n"
        ));
        for l in 0..lines {
            let sign = ['+', '-', ' '][l % 3];
            out.push_str(&format!(
                "{sign}    let value_{l} = compute_something({f}, {l}) + another_call({l});\n"
            ));
        }
    }
    out
}

#[test]
fn panel_stays_under_the_tree_limits_with_a_5000_line_diff() {
    for (files, lines) in [(50, 100), (1, 5000), (5000, 1)] {
        let fake = host();
        let diff = big_diff(files, lines);
        assert!(diff.lines().count() >= 5000);
        on_gh(&fake, move |args| {
            if args[1] == "diff" {
                ok(&diff)
            } else {
                gh_ok(args)
            }
        });
        click(&fake, VIEW, "open-panel|northwind/parla|385").unwrap();
        let (_, tree) = opened_panel(&fake);
        view::validate(&tree).unwrap();
        assert!(tree.nodes.len() <= view::MAX_NODES);
        assert!(view::size(&tree) <= view::MAX_BYTES);
        let shown: usize = diffs(&tree)
            .iter()
            .flat_map(|d| &d.hunks)
            .map(|h| h.lines.len())
            .sum();
        assert!(shown > 0 && shown <= 1500, "{files}x{lines}: {shown} lines");
        assert_eq!(tab_labels(&tree).1.len(), 4);
        match (files, lines) {
            (50, 100) => {
                assert_eq!(shown, 1500);
                assert_text(&tree, "35 more files on GitHub");
            }
            (1, 5000) => assert_text(&tree, "This diff was cut short. See the rest on GitHub."),
            _ => assert_text(&tree, "4940 more files on GitHub"),
        }
    }
}

#[test]
fn panel_with_long_lines_is_cut_by_bytes() {
    let fake = host();
    let mut diff = String::new();
    for f in 0..40 {
        diff.push_str(&format!(
            "diff --git a/f{f}.txt b/f{f}.txt\n--- a/f{f}.txt\n+++ b/f{f}.txt\n@@ -1,30 +1,30 @@\n"
        ));
        for _ in 0..30 {
            diff.push_str(&format!("+{}\n", "x".repeat(2000)));
        }
    }
    on_gh(&fake, move |args| {
        if args[1] == "diff" {
            ok(&diff)
        } else {
            gh_ok(args)
        }
    });
    click(&fake, VIEW, "open-panel|northwind/parla|385").unwrap();
    let (_, tree) = opened_panel(&fake);
    view::validate(&tree).unwrap();
    assert!(view::size(&tree) > view::MAX_BYTES / 2);
    assert_text(&tree, "This diff was cut short. See the rest on GitHub.");
}

#[test]
fn panel_without_a_diff_still_opens() {
    let fake = host();
    on_gh(&fake, |args| {
        if args[1] == "diff" {
            Err(Error::Limit("exec: stdout over 1 MB".into()))
        } else {
            gh_ok(args)
        }
    });
    click(&fake, VIEW, "open-panel|northwind/parla|385").unwrap();
    let (_, tree) = opened_panel(&fake);
    view::validate(&tree).unwrap();
    assert_text(
        &tree,
        "The diff is too large or could not be loaded. Open the pull request on GitHub to see it.",
    );
    assert_text(&tree, "parla.json  +214 \u{2212}186");
    assert!(diffs(&tree).is_empty());
}

#[test]
fn panel_shows_a_failure_with_retry() {
    let fake = host();
    let signed_in = Rc::new(RefCell::new(false));
    let state = signed_in.clone();
    on_gh(&fake, move |args| {
        if *state.borrow() {
            gh_ok(args)
        } else {
            exit(4, "gh auth login")
        }
    });
    click(&fake, VIEW, "open-panel|northwind/parla|385").unwrap();
    let (panel, tree) = opened_panel(&fake);
    view::validate(&tree).unwrap();
    assert_text(&tree, "gh is not signed in");
    assert_eq!(
        buttons(&tree),
        [
            ("copy-login".to_string(), "Copy".to_string()),
            (
                "refresh-panel|northwind/parla|385".to_string(),
                "Retry".to_string()
            ),
        ]
    );
    *signed_in.borrow_mut() = true;
    click(&fake, &panel, "refresh-panel|northwind/parla|385").unwrap();
    assert_eq!(tab_labels(&last_update(&fake, &panel)).1.len(), 4);
}

// Pieces.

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
    // A clock behind the timestamp never goes negative.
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
    assert_eq!(cards::language("LICENSE"), ("Text", None));
    assert_eq!(cards::language("notes.unknown"), ("Text", None));
}

#[test]
fn diff_parser_reads_git_output() {
    let files = panel::parse_diff(PR_DIFF);
    let paths: Vec<&str> = files.iter().map(|f| f.path.as_str()).collect();
    assert_eq!(
        paths,
        [
            "assets/themes/parla.json",
            "crates/settings/src/model.rs",
            "docs/design/logo.png"
        ]
    );
    assert!(!files[0].binary && files[2].binary);
    assert!(files[2].hunks.is_empty());
    // "\ No newline at end of file" is not a line of the file.
    assert_eq!(files[1].hunks[0].lines.len(), 2);
    // A removed line that looks like a file header stays a removed line.
    let tricky = "diff --git a/a.sql b/a.sql\n--- a/a.sql\n+++ b/a.sql\n@@ -1,2 +1,2 @@\n--- a comment\n+++ b/still a line\n";
    let files = panel::parse_diff(tricky);
    assert_eq!(files[0].path, "a.sql");
    assert_eq!(files[0].hunks[0].lines.len(), 2);
    assert_eq!(files[0].hunks[0].lines[0].text, "-- a comment");
    assert!(panel::parse_diff("").is_empty());
}

#[test]
fn failure_cards_are_valid_trees() {
    for failure in [
        Failure::NotSignedIn,
        Failure::Missing,
        Failure::TooMany,
        Failure::TooLarge,
        Failure::NotFound,
        Failure::Other(None),
        Failure::Other(Some(2)),
        Failure::Refused("Can not approve your own pull request".into()),
        Failure::Declined,
    ] {
        let card = cards::failure(&failure, ids::retry(PR_URL));
        view::validate(&card.tree.build()).unwrap();
        view::validate(&panel::failed(&failure, &repo(), "385")).unwrap();
    }
}

// Replies and reviews.

const FORM: &str = "compose-form|northwind/parla|385";
/// Everything a `*` refuses, in one text.
const AWKWARD: &str = "-why? see #12 at https://example.test/a/../b, 100% sure\nsecond line";

/// `gh_ok`, and every write succeeds without output.
fn gh_writes_ok(args: &[String]) -> Result<ExecOutput, Error> {
    match args
        .iter()
        .map(String::as_str)
        .collect::<Vec<_>>()
        .as_slice()
    {
        ["pr", "comment", ..] | ["pr", "review", ..] => ok(""),
        _ => gh_ok(args),
    }
}

fn writes(calls: &Calls) -> Vec<Vec<String>> {
    calls
        .borrow()
        .iter()
        .filter(|call| matches!(call[1].as_str(), "comment" | "review"))
        .cloned()
        .collect()
}

/// A host with the panel open on the fixture pull request.
fn open_panel_with(
    respond: impl Fn(&[String]) -> Result<ExecOutput, Error> + 'static,
) -> (FakeHost, Calls, String) {
    let fake = host();
    let calls = on_gh(&fake, respond);
    click(&fake, VIEW, "open-panel|northwind/parla|385").unwrap();
    let (panel, _) = opened_panel(&fake);
    calls.borrow_mut().clear();
    (fake, calls, panel)
}

/// A press of `button` in the form `form` with `text` in its field, as the
/// host sends it: the fields, then the pressed button.
fn submit_with(
    fake: &FakeHost,
    view: &str,
    form: &str,
    button: &str,
    text: &str,
) -> Result<(), Error> {
    fake.set_invocation(Invocation::UserAction);
    GithubPreviewer::view_event(
        view.into(),
        Event::Submit(SubmitEvent {
            form: form.into(),
            values: vec![
                (ids::BODY.to_string(), FieldValue::Text(text.into())),
                (button.to_string(), FieldValue::Toggle(true)),
            ],
        }),
    )
}

fn submit(fake: &FakeHost, view: &str, button: &str, text: &str) -> Result<(), Error> {
    submit_with(fake, view, FORM, button, text)
}

fn shown(fake: &FakeHost, view: &str) -> ViewTree {
    let tree = fake.view_tree(view).expect("the view has a tree");
    view::validate(&tree).unwrap();
    tree
}

fn form_ids(tree: &ViewTree) -> Vec<String> {
    tree.nodes
        .iter()
        .filter(|n| matches!(n.kind, NodeKind::Form))
        .map(|n| n.id.clone().unwrap())
        .collect()
}

/// The reply field: its id and the value the tree gives it.
fn field(tree: &ViewTree) -> (String, view::TextInput) {
    let mut fields = tree.nodes.iter().filter_map(|n| match &n.kind {
        NodeKind::Input(f) => Some((n.id.clone().unwrap(), f.clone())),
        _ => None,
    });
    let field = fields.next().expect("no text field");
    assert!(fields.next().is_none(), "more than one text field");
    field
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

fn look_of(tree: &ViewTree, id: &str) -> ButtonLook {
    tree.nodes
        .iter()
        .find_map(|n| match &n.kind {
            NodeKind::Button(b) if n.id.as_deref() == Some(id) => Some(b.look),
            _ => None,
        })
        .expect("no such button")
}

#[test]
fn the_four_write_commands_and_their_shapes() {
    let fake = host();
    let calls = on_gh(&fake, gh_writes_ok);
    fake.set_invocation(Invocation::UserAction);
    gh::pr_comment(&repo(), "385", "  Looks good  ").unwrap();
    gh::pr_review(&repo(), "385", Review::Approve, None).unwrap();
    gh::pr_review(&repo(), "385", Review::Approve, Some("  ")).unwrap();
    gh::pr_review(&repo(), "385", Review::Approve, Some(" Ship it ")).unwrap();
    gh::pr_review(&repo(), "385", Review::RequestChanges, Some("Docs first")).unwrap();
    assert_eq!(
        *calls.borrow(),
        [
            args(&[
                "pr",
                "comment",
                "385",
                "-R",
                "northwind/parla",
                "--body=Looks good"
            ]),
            args(&["pr", "review", "385", "-R", "northwind/parla", "--approve"]),
            args(&["pr", "review", "385", "-R", "northwind/parla", "--approve"]),
            args(&[
                "pr",
                "review",
                "385",
                "-R",
                "northwind/parla",
                "--approve",
                "--body=Ship it"
            ]),
            args(&[
                "pr",
                "review",
                "385",
                "-R",
                "northwind/parla",
                "--request-changes",
                "--body=Docs first"
            ]),
        ]
    );
    for call in calls.borrow().iter() {
        assert!(
            matches_a_write_shape(call),
            "{call:?} matches no write shape"
        );
        assert!(!matches_a_shape(call), "{call:?} matches a read shape");
    }
    // And no read is a write.
    assert!(!matches_a_write_shape(&args(&[
        "pr",
        "diff",
        "385",
        "-R",
        "northwind/parla"
    ])));

    // Nothing to post runs nothing.
    calls.borrow_mut().clear();
    assert!(gh::pr_comment(&repo(), "385", " \n ").is_err());
    assert!(gh::pr_review(&repo(), "385", Review::RequestChanges, None).is_err());
    assert!(gh::pr_review(&repo(), "385", Review::RequestChanges, Some(" ")).is_err());
    assert!(calls.borrow().is_empty());
}

#[test]
fn an_awkward_body_travels_unchanged_in_one_argument() {
    let fake = host();
    let calls = on_gh(&fake, gh_writes_ok);
    fake.set_invocation(Invocation::UserAction);
    gh::pr_comment(&repo(), "385", AWKWARD).unwrap();
    gh::pr_review(&repo(), "385", Review::RequestChanges, Some(AWKWARD)).unwrap();
    let calls = calls.borrow();
    assert_eq!(calls[0].len(), 6);
    assert_eq!(calls[0][5], format!("--body={AWKWARD}"));
    assert_eq!(calls[1].len(), 7);
    assert_eq!(calls[1][6], format!("--body={AWKWARD}"));
    assert!(calls.iter().all(|call| matches_a_write_shape(call)));
}

#[test]
fn the_conversation_tab_ends_with_one_field_and_its_four_buttons() {
    let (fake, _, panel) = open_panel_with(gh_ok);
    let tree = shown(&fake, &panel);
    assert_eq!(form_ids(&tree), [FORM]);
    let (id, input) = field(&tree);
    assert_eq!(id, "body");
    assert_eq!(input.label, "Reply");
    assert_eq!(input.placeholder.as_deref(), Some("Write a reply"));
    assert_eq!(input.value, "");
    assert_eq!(look_of(&tree, "reply"), ButtonLook::Primary);
    assert_eq!(look_of(&tree, "approve"), ButtonLook::Default);
    assert_eq!(look_of(&tree, "request-changes"), ButtonLook::Default);
    let browse = format!("browse|{PR_URL}");
    assert_eq!(look_of(&tree, &browse), ButtonLook::Ghost);
    assert!(callouts(&tree).is_empty());
    assert_text(
        &tree,
        "Posted as you through gh. Parla asks before each post.",
    );
    // One form holds the field and all four buttons, in this order, so
    // every post carries the text. The plugin draws no confirmation.
    let form = tree
        .nodes
        .iter()
        .position(|n| matches!(n.kind, NodeKind::Form))
        .unwrap();
    let inside = |id: &str| {
        let mut at = tree
            .nodes
            .iter()
            .position(|n| n.id.as_deref() == Some(id))
            .unwrap();
        loop {
            match tree.nodes[at].parent {
                Some(parent) if parent as usize == form => return true,
                Some(parent) => at = parent as usize,
                None => return false,
            }
        }
    };
    for id in [
        "body",
        "reply",
        "approve",
        "request-changes",
        browse.as_str(),
    ] {
        assert!(inside(id), "{id} is outside the form");
    }
    let labels: Vec<String> = buttons(&tree)
        .into_iter()
        .map(|(_, label)| label)
        .filter(|label| {
            ["Reply", "Approve", "Request changes", "Open on GitHub"].contains(&label.as_str())
        })
        .collect();
    assert_eq!(
        labels,
        ["Reply", "Approve", "Request changes", "Open on GitHub"]
    );
    for gone in ["Confirm", "Cancel"] {
        assert!(!buttons(&tree).iter().any(|(_, label)| label == gone));
    }
    assert_no_text(&tree, "as you?");
}

#[test]
fn a_reply_is_posted_toasted_and_the_panel_loaded_again() {
    let (fake, calls, panel) = open_panel_with(gh_writes_ok);
    fake.advance(60_000);
    submit(&fake, &panel, ids::REPLY, &format!("  {AWKWARD} ")).unwrap();
    assert_eq!(
        *calls.borrow(),
        [
            args(&[
                "pr",
                "comment",
                "385",
                "-R",
                "northwind/parla",
                &format!("--body={AWKWARD}")
            ]),
            args(&[
                "pr",
                "view",
                "385",
                "-R",
                "northwind/parla",
                "--json",
                gh::PR_PANEL_FIELDS
            ]),
            args(&["pr", "diff", "385", "-R", "northwind/parla"]),
        ]
    );
    // The host asked about exactly that write, once.
    assert_eq!(fake.exec_write_prompts(), writes(&calls));
    assert_eq!(
        fake.toasts(),
        [("Reply posted".to_string(), ToastKind::Success)]
    );
    // The field left the view before the new tree arrived, so the host
    // dropped the posted text; the new tree has an empty one.
    let ui = fake.ui_calls();
    let cleared = ui
        .iter()
        .position(|c| matches!(c, UiCall::Patch { node, tree, .. } if node == "compose" && tree.nodes.len() == 1))
        .expect("the form was not cleared");
    let updated = ui
        .iter()
        .rposition(|c| matches!(c, UiCall::Update { .. }))
        .unwrap();
    assert!(cleared < updated);
    let tree = shown(&fake, &panel);
    assert_text(&tree, "via gh pr view 385 · 09:15 UTC");
    assert_eq!(form_ids(&tree), [FORM]);
    assert_eq!(field(&tree).1.value, "");
    assert!(callouts(&tree).is_empty());
}

#[test]
fn an_empty_reply_runs_nothing() {
    let (fake, calls, panel) = open_panel_with(gh_writes_ok);
    let before = fake.ui_calls().len();
    for text in ["", "   ", "\n\t "] {
        submit(&fake, &panel, ids::REPLY, text).unwrap();
    }
    // A submit without the field at all.
    GithubPreviewer::view_event(
        panel.clone(),
        Event::Submit(SubmitEvent {
            form: FORM.into(),
            values: vec![(ids::REPLY.to_string(), FieldValue::Toggle(true))],
        }),
    )
    .unwrap();
    assert!(calls.borrow().is_empty());
    assert!(fake.exec_write_prompts().is_empty(), "nothing to ask about");
    assert_eq!(fake.ui_calls().len(), before);
}

/// Which button was pressed is the last value of the submit, and only that:
/// without it, or with anything else there, nothing is posted.
#[test]
fn only_the_pressed_button_named_last_decides_what_is_posted() {
    let (fake, calls, panel) = open_panel_with(gh_writes_ok);
    let before = fake.ui_calls().len();
    let text = || (ids::BODY.to_string(), FieldValue::Text("Hello".into()));
    let pressed = |id: &str, on: bool| (id.to_string(), FieldValue::Toggle(on));
    for values in [
        // An older host: the fields only.
        vec![text()],
        Vec::new(),
        // The button is not last, or is not pressed.
        vec![pressed(ids::APPROVE, true), text()],
        vec![text(), pressed(ids::APPROVE, false)],
        // No button of the form.
        vec![text(), pressed("merge", true)],
        vec![text(), pressed("submit", true)],
        vec![text(), pressed(FORM, true)],
        vec![text(), pressed("", true)],
        // A text field named like a button is no press.
        vec![
            text(),
            (ids::APPROVE.to_string(), FieldValue::Text("x".into())),
        ],
        vec![
            text(),
            (ids::REPLY.to_string(), FieldValue::Choice("x".into())),
        ],
    ] {
        fake.set_invocation(Invocation::UserAction);
        GithubPreviewer::view_event(
            panel.clone(),
            Event::Submit(SubmitEvent {
                form: FORM.into(),
                values,
            }),
        )
        .unwrap();
    }
    assert!(calls.borrow().is_empty());
    assert!(fake.exec_write_prompts().is_empty());
    assert_eq!(fake.ui_calls().len(), before);

    // The last value wins over an earlier one.
    fake.set_invocation(Invocation::UserAction);
    GithubPreviewer::view_event(
        panel.clone(),
        Event::Submit(SubmitEvent {
            form: FORM.into(),
            values: vec![
                pressed(ids::REQUEST_CHANGES, true),
                text(),
                pressed(ids::REPLY, true),
            ],
        }),
    )
    .unwrap();
    assert_eq!(writes(&calls).len(), 1);
    assert_eq!(writes(&calls)[0][1], "comment");
}

#[test]
fn open_on_github_in_the_form_opens_the_pull_request_and_posts_nothing() {
    let (fake, calls, panel) = open_panel_with(gh_writes_ok);
    submit(&fake, &panel, &format!("browse|{PR_URL}"), "a draft").unwrap();
    assert!(calls.borrow().is_empty());
    assert!(fake.exec_write_prompts().is_empty());
    assert!(
        fake.ui_calls()
            .iter()
            .any(|c| matches!(c, UiCall::OpenUrl { url } if url == PR_URL)),
        "{:?}",
        fake.ui_calls().last()
    );
    // Another address in that place opens nothing.
    let before = fake.ui_calls().len();
    submit(&fake, &panel, "browse|https://example.test/x", "").unwrap();
    assert_eq!(fake.ui_calls().len(), before);
}

#[test]
fn an_approval_is_posted_with_or_without_a_comment() {
    let (fake, calls, panel) = open_panel_with(gh_writes_ok);
    submit(&fake, &panel, ids::APPROVE, "  ").unwrap();
    assert_eq!(
        writes(&calls),
        [args(&[
            "pr",
            "review",
            "385",
            "-R",
            "northwind/parla",
            "--approve"
        ])]
    );
    assert_eq!(
        fake.toasts(),
        [("Pull request approved".to_string(), ToastKind::Success)]
    );
    // Loaded again.
    assert_eq!(calls.borrow().len(), 3);
    assert_eq!(form_ids(&shown(&fake, &panel)), [FORM]);

    calls.borrow_mut().clear();
    submit(&fake, &panel, ids::APPROVE, "Ship it").unwrap();
    assert_eq!(
        writes(&calls),
        [args(&[
            "pr",
            "review",
            "385",
            "-R",
            "northwind/parla",
            "--approve",
            "--body=Ship it"
        ])]
    );
    assert!(
        writes(&calls)
            .iter()
            .all(|call| matches_a_write_shape(call))
    );
    assert_eq!(
        fake.exec_write_prompts().len(),
        2,
        "each one was asked about"
    );
}

#[test]
fn request_changes_needs_a_text_before_anything_is_asked() {
    let (fake, calls, panel) = open_panel_with(gh_writes_ok);
    // Without a text: a warning, nothing runs, the user is asked nothing.
    submit(&fake, &panel, ids::REQUEST_CHANGES, " ").unwrap();
    assert!(calls.borrow().is_empty());
    assert!(fake.exec_write_prompts().is_empty());
    assert!(fake.toasts().is_empty());
    let tree = shown(&fake, &panel);
    assert_eq!(
        callouts(&tree),
        [(Tone::Warning, "Write what should change first.".to_string())]
    );
    assert_eq!(form_ids(&tree), [FORM]);

    submit(
        &fake,
        &panel,
        ids::REQUEST_CHANGES,
        "Please update the docs first.",
    )
    .unwrap();
    assert_eq!(
        writes(&calls),
        [args(&[
            "pr",
            "review",
            "385",
            "-R",
            "northwind/parla",
            "--request-changes",
            "--body=Please update the docs first."
        ])]
    );
    assert_eq!(
        fake.toasts(),
        [("Changes requested".to_string(), ToastKind::Success)]
    );
    let tree = shown(&fake, &panel);
    assert!(callouts(&tree).is_empty());
    assert_eq!(form_ids(&tree), [FORM]);
}

/// The user says no in the app's confirmation: gh never runs, nothing is
/// reloaded or toasted, and the form stays with the text and a quiet note.
#[test]
fn a_declined_post_runs_nothing_and_keeps_the_text() {
    for (button, text) in [
        (ids::REPLY, "Hello"),
        (ids::APPROVE, ""),
        (ids::APPROVE, "Ship it"),
        (ids::REQUEST_CHANGES, "Docs first"),
    ] {
        let (fake, calls, panel) = open_panel_with(gh_writes_ok);
        fake.answer_exec_writes(false);
        let before = shown(&fake, &panel);
        submit(&fake, &panel, button, text).unwrap();
        assert!(calls.borrow().is_empty(), "{button}: gh ran");
        assert_eq!(fake.exec_write_prompts().len(), 1, "{button}");
        assert!(fake.toasts().is_empty(), "{button}");
        let tree = shown(&fake, &panel);
        assert_eq!(
            callouts(&tree),
            [(Tone::Muted, "Not posted.".to_string())],
            "{button}"
        );
        // The same field with the same value: the host keeps the text.
        assert_eq!(field(&tree), field(&before));
        assert_eq!(form_ids(&tree), [FORM]);
        assert!(
            !fake
                .ui_calls()
                .iter()
                .any(|c| matches!(c, UiCall::Patch { tree, .. } if tree.nodes.len() == 1)),
            "the form was cleared"
        );

        // Allowed the next time, the note goes with the reload.
        fake.answer_exec_writes(true);
        submit(&fake, &panel, button, text).unwrap();
        assert_eq!(writes(&calls).len(), 1, "{button}");
        assert!(callouts(&shown(&fake, &panel)).is_empty());
    }
}

#[test]
fn a_refused_approval_shows_the_reason_and_keeps_the_text() {
    let (fake, calls, panel) = open_panel_with(|args| {
        if args[1] == "review" {
            let long = "x".repeat(300);
            exit(
                1,
                &format!(
                    "\nfailed to create review: GraphQL: Can not approve your own pull request \
                     (addPullRequestReview)\n{long}\n"
                ),
            )
        } else {
            gh_ok(args)
        }
    });
    let before = shown(&fake, &panel);
    submit(&fake, &panel, ids::APPROVE, "Ship it").unwrap();

    // Only the write ran: no reload, no probe of the account.
    assert_eq!(calls.borrow().len(), 1);
    assert!(fake.toasts().is_empty());
    let tree = shown(&fake, &panel);
    assert_eq!(
        callouts(&tree),
        [(
            Tone::Danger,
            "failed to create review: GraphQL: Can not approve your own pull request \
             (addPullRequestReview)"
                .to_string()
        )]
    );
    assert_text(&tree, "Not posted");
    // The field is the same node with the same value as before, which is
    // what makes the host keep the text the user typed.
    assert_eq!(field(&tree), field(&before));
    assert_eq!(form_ids(&tree), [FORM]);
    assert!(
        !fake
            .ui_calls()
            .iter()
            .any(|c| matches!(c, UiCall::Patch { tree, .. } if tree.nodes.len() == 1)),
        "the form was cleared"
    );
}

#[test]
fn write_failures_are_told_apart() {
    for (answer, wanted) in [
        (
            exit(
                4,
                "To get started with GitHub CLI, please run:  gh auth login",
            ),
            "gh is not signed in",
        ),
        (
            exit(1, "HTTP 429: secondary rate limit"),
            "Too many requests, try again in a minute",
        ),
        (
            exit(
                1,
                "GraphQL: Could not resolve to a PullRequest with the number of 385.",
            ),
            "Not found, or your gh account cannot see it",
        ),
        (exit(1, ""), "gh could not post this. Try again."),
        (
            Err(Error::Limit("exec rate".into())),
            "Too many requests, try again in a minute",
        ),
        (
            Err(Error::Limit("exec argument size".into())),
            "This text is too long to post",
        ),
        (Err(Error::Denied("exec: gh".into())), "gh was not found"),
    ] {
        let (fake, calls, panel) = open_panel_with(move |args| {
            if args[1] == "comment" {
                answer.clone()
            } else {
                gh_ok(args)
            }
        });
        submit(&fake, &panel, ids::REPLY, "Hello").unwrap();
        assert_eq!(calls.borrow().len(), 1, "{wanted}");
        assert_eq!(
            callouts(&shown(&fake, &panel)),
            [(Tone::Danger, wanted.to_string())]
        );
    }
    // A host with nobody to ask refuses the write: not posted, not a failure.
    let (fake, _, panel) = open_panel_with(|args| {
        if args[1] == "comment" {
            Err(Error::Denied("exec: nobody to confirm the write".into()))
        } else {
            gh_ok(args)
        }
    });
    submit(&fake, &panel, ids::REPLY, "Hello").unwrap();
    assert_eq!(
        callouts(&shown(&fake, &panel)),
        [(Tone::Muted, "Not posted.".to_string())]
    );
    // A long reason is clipped to 200 characters.
    let (fake, _, panel) = open_panel_with(|args| {
        if args[1] == "comment" {
            exit(1, &"é".repeat(500))
        } else {
            gh_ok(args)
        }
    });
    submit(&fake, &panel, ids::REPLY, "Hello").unwrap();
    assert_eq!(callouts(&shown(&fake, &panel))[0].1, "é".repeat(200));
}

#[test]
fn form_ids_with_a_bad_slug_or_number_are_ignored() {
    let (fake, calls, panel) = open_panel_with(gh_writes_ok);
    let before = fake.ui_calls().len();
    for form in [
        "",
        "compose-form",
        "compose-form|",
        "compose-form|northwind/parla",
        "compose-form|northwind/parla|",
        "compose-form|northwind/parla|abc",
        "compose-form|northwind/parla|0385",
        "compose-form|northwind/parla|385|1",
        "compose-form|northwind/parla|--web",
        "compose-form|-R/parla|385",
        "compose-form|northwind/..|385",
        "compose-form|northwind|385",
        "compose-form|northwind/parla/x|385",
        "compose-form|northwind/parla|385 --body=x",
        "compose-form|../parla|385",
        // The ids of the removed in-panel confirmation post nothing.
        "post-reply|northwind/parla|385",
        "post-approve|northwind/parla|385",
        "post-request-changes|northwind/parla|385",
        "ask-approve|northwind/parla|385",
        "cancel-review|northwind/parla|385",
        "post-merge|northwind/parla|385",
        // Ids of buttons and other nodes are no forms.
        "refresh-panel|northwind/parla|385",
        "open-panel|northwind/parla|385",
        "reply",
        "approve",
        "request-changes",
        "compose",
    ] {
        for button in [ids::REPLY, ids::APPROVE, ids::REQUEST_CHANGES] {
            submit_with(&fake, &panel, form, button, "Hello").unwrap();
        }
    }
    assert!(calls.borrow().is_empty());
    assert!(fake.exec_write_prompts().is_empty());
    assert_eq!(fake.ui_calls().len(), before);
}

#[test]
fn a_render_a_click_or_a_refresh_never_issues_a_write() {
    let fake = host();
    let calls = on_gh(&fake, gh_writes_ok);
    for url in [PR_URL, ISSUE_URL, COMMIT_URL, RUN_URL, BLOB_URL, GIST_URL] {
        render_in(&fake, url);
    }
    click(&fake, VIEW, "open-panel|northwind/parla|385").unwrap();
    let (panel, _) = opened_panel(&fake);
    click(&fake, &panel, "refresh-panel|northwind/parla|385").unwrap();
    // A click is never a post: not on a button of the form, not on the
    // form, not on the ids the in-panel confirmation used to have.
    for id in [
        ids::REPLY,
        ids::APPROVE,
        ids::REQUEST_CHANGES,
        FORM,
        "ask-approve|northwind/parla|385",
        "post-approve|northwind/parla|385",
    ] {
        click(&fake, &panel, id).unwrap();
    }
    GithubPreviewer::view_event(
        panel.clone(),
        Event::Tab(IndexEvent {
            node: "tab|northwind/parla|385".into(),
            index: 3,
        }),
    )
    .unwrap();
    GithubPreviewer::view_event(
        panel.clone(),
        Event::Change(view::ChangeEvent {
            node: ids::BODY.into(),
            value: FieldValue::Text("typing".into()),
        }),
    )
    .unwrap();
    fake.set_invocation(Invocation::Background);
    GithubPreviewer::view_event(panel.clone(), Event::Refresh).unwrap();
    assert!(!calls.borrow().is_empty());
    assert!(writes(&calls).is_empty());
    assert!(fake.exec_write_prompts().is_empty());
    assert_all_allowed(&calls);

    // And outside a user action the host refuses one: the panel says why.
    submit(&fake, &panel, ids::REPLY, "Hello").unwrap_or(());
    fake.set_invocation(Invocation::Background);
    let refused = GithubPreviewer::view_event(
        panel.clone(),
        Event::Submit(SubmitEvent {
            form: FORM.into(),
            values: vec![
                (ids::BODY.to_string(), FieldValue::Text("Hello".into())),
                (ids::REPLY.to_string(), FieldValue::Toggle(true)),
            ],
        }),
    );
    assert!(refused.is_ok());
    assert_eq!(writes(&calls).len(), 1, "only the user's own submit ran");
}

#[test]
fn compose_states_are_valid_trees() {
    let failed = panel::write_failure(&Failure::Refused("x".repeat(200)));
    let warning = panel::Notice::Warning(strings::WRITE_FIRST.to_string());
    let declined = panel::write_failure(&Failure::Declined);
    assert_eq!(declined, panel::Notice::Declined);
    for notice in [None, Some(&failed), Some(&warning), Some(&declined)] {
        view::validate(&panel::compose(&repo(), "385", notice).build()).unwrap();
    }
    view::validate(&panel::compose_cleared().build()).unwrap();
}

#[test]
fn a_full_panel_still_has_room_for_a_notice() {
    let (fake, _, panel) = open_panel_with(move |args| {
        if args[1] == "diff" {
            ok(big_diff(50, 100))
        } else if args[1] == "review" {
            exit(1, &"x".repeat(400))
        } else {
            gh_ok(args)
        }
    });
    submit(&fake, &panel, ids::REQUEST_CHANGES, "").unwrap();
    let tree = shown(&fake, &panel);
    assert_eq!(callouts(&tree)[0].0, Tone::Warning);
    submit(&fake, &panel, ids::REQUEST_CHANGES, "Docs first").unwrap();
    let tree = shown(&fake, &panel);
    assert_eq!(callouts(&tree), [(Tone::Danger, "x".repeat(200))]);
    assert!(tree.nodes.len() <= view::MAX_NODES);
    assert!(view::size(&tree) <= view::MAX_BYTES);
}

// Markdown in the panel.

/// What `gh pr view` prints for the panel, with another description and
/// `comments` comments and reviews that all say `comment`.
fn panel_json(body: &str, comment: &str, comments: usize) -> String {
    let mut pr: serde_json::Value = serde_json::from_str(PR_PANEL).unwrap();
    pr["body"] = body.into();
    for key in ["comments", "reviews"] {
        let first = pr[key][0].clone();
        let list = pr[key].as_array_mut().unwrap();
        while list.len() < comments {
            list.push(first.clone());
        }
        for item in list {
            item["body"] = comment.into();
        }
    }
    pr.to_string()
}

fn panel_showing(json: String, diff: String) -> ViewTree {
    let fake = host();
    on_gh(&fake, move |args| match args[1].as_str() {
        "view" => ok(&json),
        "diff" => ok(&diff),
        _ => gh_ok(args),
    });
    click(&fake, VIEW, "open-panel|northwind/parla|385").unwrap();
    let (_, tree) = opened_panel(&fake);
    view::validate(&tree).unwrap();
    assert!(tree.nodes.len() <= view::MAX_NODES, "{}", tree.nodes.len());
    assert!(
        view::size(&tree) <= view::MAX_BYTES,
        "{}",
        view::size(&tree)
    );
    tree
}

/// The text and the address of every link span.
fn link_spans(tree: &ViewTree) -> Vec<(String, String)> {
    tree.nodes
        .iter()
        .filter_map(|n| match &n.kind {
            NodeKind::Text(spans) => Some(spans),
            _ => None,
        })
        .flatten()
        .filter_map(|s| Some((s.text.clone(), s.link.clone()?)))
        .collect()
}

#[test]
fn the_panel_draws_the_description_and_the_comments_as_markdown() {
    let body = "## Summary\n\n\
        Makes **Parla Light** the default. See [#380](https://github.com/northwind/parla/issues/380) \
        and [the notes](https://example.com/notes).\n\n\
        - [x] renames `Paper`\n- [ ] docs\n\n\
        ```rust\nlet ring = focus();\n```\n";
    let comment = "> Docs still say Paper.\n\nFixed in `site/`, **thanks**.";
    let tree = panel_showing(panel_json(body, comment, 2), PR_DIFF.into());

    // Overview: the description.
    assert!(
        tree.nodes
            .iter()
            .any(|n| n.kind == NodeKind::Heading("Summary".into()))
    );
    assert_text(
        &tree,
        "Makes Parla Light the default. See #380 and the notes (https://example.com/notes).",
    );
    assert_text(&tree, "\u{2713} renames Paper\n\u{25a1} docs");
    let code = code_blocks(&tree);
    assert_eq!(code.len(), 1);
    assert_eq!(
        (code[0].text.as_str(), code[0].language.as_deref()),
        ("let ring = focus();", Some("rust"))
    );
    // Only the github.com link is a link; the other one is text.
    assert_eq!(
        link_spans(&tree),
        [(
            "#380".to_string(),
            "https://github.com/northwind/parla/issues/380".to_string()
        )]
    );
    // Conversation: two comments and the two reviews, each a quote in a
    // card and a line.
    let all = texts(&tree);
    let count = |wanted: &str| all.iter().filter(|t| *t == wanted).count();
    assert_eq!(count("Docs still say Paper."), 4);
    assert_eq!(count("Fixed in site/, thanks."), 4);
    let cards: Vec<usize> = (0..tree.nodes.len())
        .filter(|&i| matches!(tree.nodes[i].kind, NodeKind::Card))
        .collect();
    assert_eq!(cards.len(), 4);
    for card in cards {
        assert_eq!(tree.nodes[card + 1].parent, Some(card as u32));
        assert_eq!(
            texts(&ViewTree {
                nodes: vec![tree.nodes[card + 1].clone()]
            }),
            ["Docs still say Paper."]
        );
    }
    // Nothing is left as raw markdown.
    for raw in ["## ", "**", "- [", "```", "> Docs", "`"] {
        assert_no_text(&tree, raw);
    }
}

#[test]
fn a_description_without_text_still_says_so() {
    let tree = panel_showing(panel_json(" \n", "", 2), PR_DIFF.into());
    assert_text(&tree, "No description provided.");
}

#[test]
fn huge_markdown_bodies_are_cut_with_a_link_and_leave_room_for_the_diff() {
    let unit = "## Title\n\nSome **bold** text with `code` and a [link](https://github.com/northwind/parla).\n\n\
                - [x] one\n- [ ] two\n\n```rust\nlet x = 1;\n```\n\n> quoted\n\n| a | b |\n|---|---|\n| 1 | 2 |\n\n";
    let body = unit.repeat(300 * 1024 / unit.len() + 1);
    assert!(body.len() >= 300 * 1024);
    let comment = &body[..100 * 1024];
    let whole = |tree: &ViewTree| -> Vec<String> {
        link_spans(tree)
            .into_iter()
            .filter(|(text, _)| text == "Show on GitHub")
            .map(|(_, url)| url)
            .collect()
    };

    // The description links to the pull request, a comment to itself and a
    // review, which has no address of its own, to the pull request.
    let tree = panel_showing(panel_json(&body, comment, 2), big_diff(50, 100));
    let mut links = whole(&tree);
    assert_eq!(links.remove(0), PR_URL);
    links.sort();
    assert_eq!(
        links,
        [
            PR_URL.to_string(),
            PR_URL.to_string(),
            format!("{PR_URL}#issuecomment-1"),
            format!("{PR_URL}#issuecomment-2"),
        ]
    );

    // The description, then the 30 newest of the 80 remarks.
    let tree = panel_showing(panel_json(&body, comment, 40), big_diff(50, 100));
    assert_eq!(whole(&tree).len(), 31);
    assert_text(&tree, "50 more comments on GitHub");
    // Every link span is one the app opens.
    for (_, url) in link_spans(&tree) {
        assert!(url.starts_with("https://github.com/"), "{url}");
    }
    // The diff still gets a good share.
    let shown: usize = diffs(&tree)
        .iter()
        .flat_map(|d| &d.hunks)
        .map(|h| h.lines.len())
        .sum();
    assert!(shown >= 500, "{shown} diff lines");
}

#[test]
fn the_fullest_panel_stays_under_the_tree_limits() {
    let body = "word ".repeat(60_000);
    let mut pr: serde_json::Value = serde_json::from_str(&panel_json(&body, &body, 40)).unwrap();
    let check = pr["statusCheckRollup"][0].clone();
    let checks = pr["statusCheckRollup"].as_array_mut().unwrap();
    while checks.len() < 150 {
        let mut next = check.clone();
        next["name"] = "n".repeat(300).into();
        next["workflowName"] = "w".repeat(300).into();
        checks.push(next);
    }
    let file = pr["files"][0].clone();
    let files = pr["files"].as_array_mut().unwrap();
    for i in files.len()..400 {
        let mut next = file.clone();
        next["path"] = format!("crates/some/long/directory/name_{i}/src/file_{i}.rs").into();
        files.push(next);
    }
    // `panel_showing` checks the tree and both limits.
    let tree = panel_showing(pr.to_string(), big_diff(50, 100));
    assert_eq!(tab_labels(&tree).1.len(), 4);
    assert_text(
        &tree,
        "Posted as you through gh. Parla asks before each post.",
    );
}

// Issues from a message.

const ISSUE_PERMALINK: &str = "https://example.test/archives/C1/p1700000000000100";
const ISSUE_TEXT: &str = "  Focus ring fails 3:1 in dark mode  \nSeen in https://github.com/northwind/parla/pull/385 \
and https://github.com/northwind/infra/issues/7.\n-not a flag? #12 100%";
const CREATED: &str = "https://github.com/northwind/parla/issues/392";

/// What the app hands the plugin when the user picks "Create issue from
/// message": the message text, its link and the links in it.
fn draft_event(text: &str, link: &str, urls: &[&str]) -> Event {
    let mut values = vec![
        (ids::ISSUE_TEXT.to_string(), FieldValue::Text(text.into())),
        (ids::ISSUE_LINK.to_string(), FieldValue::Text(link.into())),
    ];
    values.extend(
        urls.iter()
            .map(|u| (ids::ISSUE_URL.to_string(), FieldValue::Text((*u).into()))),
    );
    Event::Submit(SubmitEvent {
        form: ids::ISSUE_DRAFT.into(),
        values,
    })
}

/// Opens the issue form for the fixture message; returns its panel.
fn open_issue_form(
    respond: impl Fn(&[String]) -> Result<ExecOutput, Error> + 'static,
) -> (FakeHost, Calls, String) {
    let fake = host();
    let calls = on_gh(&fake, respond);
    fake.set_invocation(Invocation::UserAction);
    GithubPreviewer::view_event(
        "github:9".into(),
        draft_event(
            ISSUE_TEXT,
            ISSUE_PERMALINK,
            &[
                "https://github.com/northwind/parla/pull/385",
                "https://github.com/northwind/infra/issues/7",
                "https://gist.github.com/mvidal/0a1b2c3d4e5f60718293a4b5c6d7e8f9",
                "https://example.test/not/github",
            ],
        ),
    )
    .unwrap();
    let (panel, _) = fake
        .ui_calls()
        .iter()
        .find_map(|call| match call {
            UiCall::OpenPanel { panel, view, tree } => {
                assert_eq!(panel, "issue");
                Some((view.clone(), tree.clone()))
            }
            _ => None,
        })
        .expect("no issue panel was opened");
    (fake, calls, panel)
}

fn gh_issue_ok(args: &[String]) -> Result<ExecOutput, Error> {
    match args.first().map(String::as_str) {
        Some("issue") if args[1] == "create" => ok(format!("\n{CREATED}\n")),
        _ => gh_ok(args),
    }
}

/// A press of `button` in the issue form, as the host sends it.
fn submit_issue(
    fake: &FakeHost,
    view: &str,
    choice: Option<&str>,
    typed: &str,
    title: &str,
    body: &str,
    button: &str,
) -> Result<(), Error> {
    fake.set_invocation(Invocation::UserAction);
    let mut values = Vec::new();
    if let Some(choice) = choice {
        values.push((
            ids::ISSUE_REPO.to_string(),
            FieldValue::Choice(choice.into()),
        ));
    }
    values.extend([
        (
            ids::ISSUE_REPO_TYPED.to_string(),
            FieldValue::Text(typed.into()),
        ),
        (ids::ISSUE_TITLE.to_string(), FieldValue::Text(title.into())),
        (ids::ISSUE_BODY.to_string(), FieldValue::Text(body.into())),
        (button.to_string(), FieldValue::Toggle(true)),
    ]);
    GithubPreviewer::view_event(
        view.into(),
        Event::Submit(SubmitEvent {
            form: ids::ISSUE_FORM.into(),
            values,
        }),
    )
}

fn input_value(tree: &ViewTree, id: &str) -> Option<String> {
    tree.nodes.iter().find_map(|n| match &n.kind {
        NodeKind::Input(t) | NodeKind::Textarea(t) if n.id.as_deref() == Some(id) => {
            Some(t.value.clone())
        }
        _ => None,
    })
}

fn select_of(tree: &ViewTree, id: &str) -> Option<view::SelectInput> {
    tree.nodes.iter().find_map(|n| match &n.kind {
        NodeKind::Select(s) if n.id.as_deref() == Some(id) => Some(s.clone()),
        _ => None,
    })
}

#[test]
fn the_issue_form_is_prefilled_from_the_message() {
    let (fake, calls, panel) = open_issue_form(gh_issue_ok);
    // Drawing the form runs nothing.
    assert!(calls.borrow().is_empty());
    assert!(fake.exec_write_prompts().is_empty());
    let tree = shown(&fake, &panel);
    assert_eq!(form_ids(&tree), [ids::ISSUE_FORM]);
    // Title: the first line, trimmed.
    assert_eq!(
        input_value(&tree, ids::ISSUE_TITLE).as_deref(),
        Some("Focus ring fails 3:1 in dark mode")
    );
    // Body: the whole message, then the link back to it.
    let body = input_value(&tree, ids::ISSUE_BODY).unwrap();
    assert!(
        body.starts_with("Focus ring fails 3:1 in dark mode  \nSeen in"),
        "{body}"
    );
    assert!(body.ends_with(&format!("\n\n{ISSUE_PERMALINK}")), "{body}");
    // The repositories of the message's GitHub links, in order; the first
    // is picked. Gists and other sites are not repositories.
    let repos = select_of(&tree, ids::ISSUE_REPO).expect("a repository picker");
    let values: Vec<&str> = repos.options.iter().map(|c| c.value.as_str()).collect();
    assert_eq!(values, ["northwind/parla", "northwind/infra"]);
    assert_eq!(repos.value.as_deref(), Some("northwind/parla"));
    // Another repository can be typed.
    assert_eq!(
        input_value(&tree, ids::ISSUE_REPO_TYPED).as_deref(),
        Some("")
    );
    assert_text(&tree, "New issue");
    let buttons = button_ids(&tree);
    assert!(
        buttons.contains(&ids::ISSUE_CREATE.to_string()),
        "{buttons:?}"
    );
    assert!(
        buttons.contains(&ids::ISSUE_CANCEL.to_string()),
        "{buttons:?}"
    );
    assert_eq!(look_of(&tree, ids::ISSUE_CREATE), ButtonLook::Primary);
}

#[test]
fn a_message_without_github_links_asks_for_the_repository() {
    let fake = host();
    let calls = on_gh(&fake, gh_issue_ok);
    fake.set_invocation(Invocation::UserAction);
    let long = "x".repeat(400);
    GithubPreviewer::view_event(
        "github:9".into(),
        draft_event(&format!("\n\n{long}\nmore"), "", &[]),
    )
    .unwrap();
    let Some(UiCall::OpenPanel { view, .. }) = fake.ui_calls().into_iter().next() else {
        panic!("no panel");
    };
    let tree = shown(&fake, &view);
    assert!(select_of(&tree, ids::ISSUE_REPO).is_none());
    assert_eq!(
        input_value(&tree, ids::ISSUE_REPO_TYPED).as_deref(),
        Some("")
    );
    // A title is at most 256 characters; no link, no trailing blank lines.
    assert_eq!(
        input_value(&tree, ids::ISSUE_TITLE)
            .unwrap()
            .chars()
            .count(),
        256
    );
    assert_eq!(
        input_value(&tree, ids::ISSUE_BODY).as_deref(),
        Some(format!("{long}\nmore").as_str())
    );
    assert!(calls.borrow().is_empty());
}

#[test]
fn create_issue_runs_gh_issue_create_with_title_and_body_as_single_arguments() {
    let (fake, calls, panel) = open_issue_form(gh_issue_ok);
    submit_issue(
        &fake,
        &panel,
        Some("northwind/infra"),
        "",
        &format!("  {AWKWARD}  "),
        AWKWARD,
        ids::ISSUE_CREATE,
    )
    .unwrap();
    // One run, asked about first, every text one argument with its flag:
    // the title is trimmed and keeps only its first line.
    let wanted = args(&[
        "issue",
        "create",
        "-R",
        "northwind/infra",
        "--title=-why? see #12 at https://example.test/a/../b, 100% sure",
        &format!("--body={AWKWARD}"),
    ]);
    assert_eq!(*calls.borrow(), std::slice::from_ref(&wanted));
    assert_eq!(fake.exec_write_prompts(), std::slice::from_ref(&wanted));
    assert!(matches_a_write_shape(&wanted));
    assert_eq!(
        fake.toasts(),
        [("Issue created".to_string(), ToastKind::Success)]
    );
    // The panel now shows the new issue's address and opens it.
    let tree = shown(&fake, &panel);
    assert_text(&tree, CREATED);
    assert!(form_ids(&tree).is_empty());
    let open = ids::open(CREATED);
    assert!(button_ids(&tree).contains(&open), "{:?}", button_ids(&tree));
    click(&fake, &panel, &open).unwrap();
    assert!(fake.ui_calls().contains(&UiCall::OpenUrl {
        url: CREATED.to_string()
    }));
}

#[test]
fn a_typed_repository_wins_and_is_checked() {
    let (fake, calls, panel) = open_issue_form(gh_issue_ok);
    for bad in ["northwind", "north wind/parla", "-R/x", "a/b/c", "../x"] {
        submit_issue(
            &fake,
            &panel,
            Some("northwind/parla"),
            bad,
            "Title",
            "Body",
            ids::ISSUE_CREATE,
        )
        .unwrap();
        assert!(calls.borrow().is_empty(), "{bad}: gh ran");
        assert_eq!(
            callouts(&shown(&fake, &panel)),
            [(Tone::Warning, strings::ISSUE_REPO_FIRST.to_string())],
            "{bad}"
        );
    }
    submit_issue(
        &fake,
        &panel,
        Some("northwind/parla"),
        " oscar/tools ",
        "Title",
        "Body",
        ids::ISSUE_CREATE,
    )
    .unwrap();
    assert_eq!(calls.borrow()[0][3], "oscar/tools");
}

#[test]
fn an_empty_title_or_body_runs_nothing() {
    let (fake, calls, panel) = open_issue_form(gh_issue_ok);
    for (title, body, warning) in [
        ("  ", "Body", strings::ISSUE_TITLE_FIRST),
        ("Title", " \n ", strings::ISSUE_BODY_FIRST),
    ] {
        submit_issue(
            &fake,
            &panel,
            Some("northwind/parla"),
            "",
            title,
            body,
            ids::ISSUE_CREATE,
        )
        .unwrap();
        assert!(calls.borrow().is_empty());
        let tree = shown(&fake, &panel);
        assert_eq!(callouts(&tree), [(Tone::Warning, warning.to_string())]);
        // The fields keep what was typed.
        assert_eq!(input_value(&tree, ids::ISSUE_TITLE).as_deref(), Some(title));
        assert_eq!(input_value(&tree, ids::ISSUE_BODY).as_deref(), Some(body));
    }
    assert!(fake.exec_write_prompts().is_empty());
}

#[test]
fn a_declined_issue_runs_nothing_and_cancel_closes_the_form() {
    let (fake, calls, panel) = open_issue_form(gh_issue_ok);
    fake.answer_exec_writes(false);
    submit_issue(
        &fake,
        &panel,
        Some("northwind/parla"),
        "",
        "Title",
        "Body",
        ids::ISSUE_CREATE,
    )
    .unwrap();
    assert!(calls.borrow().is_empty(), "gh ran after a no");
    assert_eq!(fake.exec_write_prompts().len(), 1);
    assert!(fake.toasts().is_empty());
    let tree = shown(&fake, &panel);
    assert_eq!(
        callouts(&tree),
        [(Tone::Muted, strings::ISSUE_NOT_CREATED_DECLINED.to_string())]
    );
    assert_eq!(form_ids(&tree), [ids::ISSUE_FORM]);
    assert_eq!(
        input_value(&tree, ids::ISSUE_TITLE).as_deref(),
        Some("Title")
    );

    // Cancel closes the panel and asks nothing.
    submit_issue(
        &fake,
        &panel,
        Some("northwind/parla"),
        "",
        "Title",
        "Body",
        ids::ISSUE_CANCEL,
    )
    .unwrap();
    assert!(calls.borrow().is_empty());
    assert_eq!(fake.exec_write_prompts().len(), 1);
    assert!(
        fake.ui_calls()
            .iter()
            .any(|c| matches!(c, UiCall::Close { view } if view == &panel)),
        "{:?}",
        fake.ui_calls()
    );
}

#[test]
fn a_refused_issue_shows_why_and_keeps_the_form() {
    let (fake, calls, panel) = open_issue_form(|args| {
        if args[0] == "issue" {
            exit(
                1,
                "\nGraphQL: Could not resolve to a Repository (repository)\n",
            )
        } else {
            gh_ok(args)
        }
    });
    submit_issue(
        &fake,
        &panel,
        Some("northwind/parla"),
        "",
        "Title",
        "Body",
        ids::ISSUE_CREATE,
    )
    .unwrap();
    assert_eq!(calls.borrow().len(), 1);
    assert!(fake.toasts().is_empty());
    let tree = shown(&fake, &panel);
    assert_eq!(
        callouts(&tree),
        [(Tone::Danger, strings::NOT_FOUND.to_string())]
    );
    assert_text(&tree, strings::ISSUE_NOT_CREATED);
    assert_eq!(form_ids(&tree), [ids::ISSUE_FORM]);
    assert_eq!(input_value(&tree, ids::ISSUE_BODY).as_deref(), Some("Body"));

    let (fake, _, panel) = open_issue_form(|args| {
        if args[0] == "issue" {
            exit(1, "issues are disabled for this repository\n")
        } else {
            gh_ok(args)
        }
    });
    submit_issue(
        &fake,
        &panel,
        Some("northwind/parla"),
        "",
        "T",
        "B",
        ids::ISSUE_CREATE,
    )
    .unwrap();
    assert_eq!(
        callouts(&shown(&fake, &panel)),
        [(
            Tone::Danger,
            "issues are disabled for this repository".to_string()
        )]
    );
}

#[test]
fn issue_states_are_valid_trees() {
    let draft = issue::Draft::from_message(ISSUE_TEXT, ISSUE_PERMALINK, &[PR_URL, ISSUE_URL]);
    for notice in [
        None,
        Some(Notice::Warning(strings::ISSUE_TITLE_FIRST.into())),
        Some(Notice::Error("x".repeat(200))),
        Some(Notice::Declined),
    ] {
        view::validate(&issue::form(&draft, notice.as_ref()).build()).unwrap();
    }
    view::validate(&issue::created(Some(CREATED)).build()).unwrap();
    view::validate(&issue::created(None).build()).unwrap();
    // The biggest message still fits.
    let huge = "y".repeat(70_000);
    let draft = issue::Draft::from_message(&huge, ISSUE_PERMALINK, &[]);
    assert!(draft.body.len() <= issue::MAX_BODY_BYTES);
    view::validate(&issue::form(&draft, None).build()).unwrap();
}

fn button_ids(tree: &ViewTree) -> Vec<String> {
    tree.nodes
        .iter()
        .filter(|n| matches!(n.kind, NodeKind::Button(_)))
        .filter_map(|n| n.id.clone())
        .collect()
}
