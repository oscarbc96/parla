//! Repo tooling for the UI test layers: the mise tasks and the golden images.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use ui_testing::scenario;

fn root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../..")
}

fn read(rel: &str) -> String {
    std::fs::read_to_string(root().join(rel)).unwrap_or_else(|e| panic!("{rel}: {e}"))
}

#[test]
fn mise_has_ui_tasks() {
    let doc: toml::Table = read("mise.toml").parse().expect("mise.toml parses");
    let tasks = doc["tasks"].as_table().expect("tasks table");
    for name in [
        "test:visual",
        "test:visual:update",
        "test:visual:shots",
        "test:e2e",
    ] {
        assert!(tasks.contains_key(name), "missing mise task {name}");
    }
    let run = |n: &str| tasks[n]["run"].as_str().unwrap_or_default().to_string();
    assert!(run("test:visual").contains("--features ui_testing/visual"));
    assert!(
        !run("test").contains("--features"),
        "`test` must stay feature-free"
    );
    let env = |n: &str, k: &str| tasks[n]["env"][k].as_str().map(str::to_string);
    assert_eq!(
        env("test:visual:update", "PARLA_VISUAL_UPDATE").as_deref(),
        Some("1")
    );
    assert_eq!(
        env("test:visual:shots", "PARLA_VISUAL_SHOTS").as_deref(),
        Some("1")
    );
}

/// The quoted strings of every `helper(..)` call in `source`.
fn call_args<'a>(source: &'a str, helper: &str) -> Vec<Vec<&'a str>> {
    let open = format!("{helper}(");
    source
        .match_indices(&open)
        .filter(|(at, _)| !source[..*at].ends_with(|c: char| c.is_alphanumeric() || c == '_'))
        .map(|(at, _)| {
            let rest = &source[at + open.len()..];
            let args = &rest[..rest.find(')').unwrap_or(rest.len())];
            args.split('"').skip(1).step_by(2).collect()
        })
        .collect()
}

/// Every name a golden image may have: a library scenario, a name the visual
/// tests spell out, or a variant their helpers derive from a scenario.
fn golden_names() -> BTreeSet<String> {
    let tests = read("crates/desktop/ui_testing/tests/visual_components.rs");
    let mut names: BTreeSet<String> = scenario::all().iter().map(|s| s.name.to_string()).collect();
    names.extend(tests.split('"').skip(1).step_by(2).map(str::to_string));
    for (helper, suffix) in [("pseudo", "en_xa"), ("high_contrast", "high_contrast")] {
        for args in call_args(&tests, helper) {
            names.extend(args.first().map(|name| format!("{name}_{suffix}")));
        }
    }
    for args in call_args(&tests, "localized") {
        if let [name, code] = args[..] {
            names.insert(format!("{name}_{code}"));
        }
    }
    names
}

fn files(dir: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    for entry in std::fs::read_dir(dir).unwrap_or_else(|e| panic!("{}: {e}", dir.display())) {
        let path = entry.expect("directory entry").path();
        if path.is_dir() {
            out.extend(files(&path));
        } else {
            out.push(path);
        }
    }
    out
}

#[test]
fn every_golden_image_has_a_scenario() {
    let names = golden_names();
    let baselines = files(&Path::new(env!("CARGO_MANIFEST_DIR")).join("baselines"));
    assert!(!baselines.is_empty(), "no golden images found");
    let orphans: Vec<_> = baselines
        .iter()
        .filter(|path| {
            path.extension().is_some_and(|e| e == "png")
                && path
                    .file_name()
                    .and_then(|f| f.to_str())
                    .and_then(|f| f.split_once('@'))
                    .is_none_or(|(name, _)| !names.contains(name))
        })
        .collect();
    assert!(
        orphans.is_empty(),
        "golden images with no scenario: {orphans:#?}"
    );
}

/// The value of `key` in the GitHub plugin's English catalog.
fn github_text(key: &str) -> String {
    let ftl = read("plugins/client/github/i18n/en.ftl");
    let prefix = format!("{key} = ");
    ftl.lines()
        .find_map(|l| l.strip_prefix(&prefix))
        .unwrap_or_else(|| panic!("no {key} in the GitHub catalog"))
        .to_string()
}

/// The tab labels of a tree, without their counts.
fn tab_names(tree: &client_plugin_view::ViewTree) -> Vec<String> {
    tree.nodes
        .iter()
        .find_map(|n| match &n.kind {
            client_plugin_view::NodeKind::Tabs(labels) => Some(labels),
            _ => None,
        })
        .map(|labels| {
            labels
                .iter()
                .map(|l| {
                    l.trim_end_matches(|c: char| c.is_ascii_digit())
                        .trim_end()
                        .to_string()
                })
                .collect()
        })
        .unwrap_or_default()
}

/// The GitHub panel and window fixtures show the tabs and the text the
/// plugin draws today.
#[test]
fn github_fixtures_match_the_plugin() {
    let tabs = |keys: &[&str]| keys.iter().map(|k| github_text(k)).collect::<Vec<_>>();
    let panel = tabs(&["pr-tab-conversation", "pr-tab-checks", "pr-tab-files"]);
    let window = tabs(&[
        "pr-tab-conversation",
        "pr-tab-commits",
        "pr-tab-checks",
        "pr-tab-files",
    ]);

    let mut trees = Vec::new();
    for s in scenario::all() {
        let Some(p) = s.plugin_panel else { continue };
        if p.plugin != "GitHub" {
            continue;
        }
        let tree = p.tree.expect("a GitHub panel fixture has a tree");
        assert!(tree.header.is_some(), "{}: no header", s.name);
        assert_eq!(tab_names(&tree), panel, "{}", s.name);
        trees.push((s.name, tree));
    }
    assert!(!trees.is_empty());
    for (name, tree) in [
        ("plugin_window", scenario::plugin_window_tree()),
        ("plugin_issue_form", scenario::plugin_issue_form_tree()),
    ] {
        if name == "plugin_window" {
            assert_eq!(tab_names(&tree), panel, "{name}");
        }
        trees.push((name, tree));
    }
    for (name, tree) in [
        (
            "plugin_window_pr_files",
            scenario::plugin_pr_files_tree(false, false),
        ),
        ("github_pr_window", scenario::github_pr_window_files_tree()),
    ] {
        assert_eq!(tab_names(&tree), window, "{name}");
        trees.push((name, tree));
    }

    for (name, tree) in &trees {
        let text = format!("{:?}", tree.nodes);
        for gone in ["through gh", "Overview", "Reply on GitHub"] {
            assert!(!text.contains(gone), "{name} still says {gone:?}");
        }
    }
    let all = format!("{trees:?}");
    for key in ["posted-as-you", "issue-intro"] {
        assert!(all.contains(&github_text(key)), "no fixture shows {key}");
    }
}
