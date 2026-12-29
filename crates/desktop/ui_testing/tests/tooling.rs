//! Repo tooling for the UI test layers: the mise tasks and the golden images.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use client_plugin_view::{HeaderSpec, Node, NodeKind, ViewTree};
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

/// The messages of the GitHub plugin's English catalog, by key.
fn github_catalog() -> Vec<(String, String)> {
    read("plugins/client/github/i18n/en.ftl")
        .lines()
        .filter_map(|l| l.split_once(" = "))
        .map(|(key, message)| (key.to_string(), message.to_string()))
        .collect()
}

/// The value of `key` in the GitHub plugin's English catalog.
fn github_text(key: &str) -> String {
    github_catalog()
        .into_iter()
        .find_map(|(k, message)| (k == key).then_some(message))
        .unwrap_or_else(|| panic!("no {key} in the GitHub catalog"))
}

/// Whether `text` is `message`, where `{ $n }` or `{ $number }` stands for a
/// number. A message with any other placeable matches nothing: no fixture
/// draws one yet.
fn is_message(message: &str, text: &str) -> bool {
    match ["{ $n }", "{ $number }"]
        .iter()
        .find_map(|placeable| message.split_once(placeable))
    {
        None => message == text,
        Some((head, tail)) => text
            .strip_prefix(head)
            .and_then(|rest| rest.strip_suffix(tail))
            .is_some_and(is_number),
    }
}

fn is_number(text: &str) -> bool {
    !text.is_empty() && text.bytes().all(|b| b.is_ascii_digit())
}

/// A tree entry's line counts, as the plugin writes them: `+12 \u{2212}3`.
fn is_line_counts(text: &str) -> bool {
    text.strip_prefix('+')
        .and_then(|rest| rest.split_once(" \u{2212}"))
        .is_some_and(|(added, removed)| is_number(added) && is_number(removed))
}

/// A tab label without its count.
fn tab_name(label: &str) -> &str {
    label
        .trim_end_matches(|c: char| c.is_ascii_digit())
        .trim_end()
}

/// The tab labels of a tree, without their counts.
fn tab_names(tree: &ViewTree) -> Vec<String> {
    tree.nodes
        .iter()
        .find_map(|n| match &n.kind {
            NodeKind::Tabs(labels) => Some(labels),
            _ => None,
        })
        .map(|labels| labels.iter().map(|l| tab_name(l).to_string()).collect())
        .unwrap_or_default()
}

/// The words a tree and its header draw. Left out, being data wherever the
/// plugin draws them: code, diffs and their notes' author and body, file
/// paths, avatar names (checked apart) and code spans.
fn drawn_text<'a>(nodes: &'a [Node], header: Option<&'a HeaderSpec>) -> Vec<&'a str> {
    fn spans<'a>(out: &mut Vec<&'a str>, spans: &'a [client_plugin_view::Span]) {
        out.extend(spans.iter().filter(|s| !s.code).map(|s| s.text.as_str()));
    }
    let mut out = Vec::new();
    for node in nodes {
        match &node.kind {
            NodeKind::Heading(text)
            | NodeKind::Label(text)
            | NodeKind::Caption(text)
            | NodeKind::Chip(text) => out.push(text.as_str()),
            NodeKind::Text(text) => spans(&mut out, text),
            NodeKind::Tabs(labels) => out.extend(labels.iter().map(|l| tab_name(l))),
            NodeKind::Table(table) => {
                out.extend(table.columns.iter().map(String::as_str));
                out.extend(table.rows.iter().flatten().map(String::as_str));
            }
            NodeKind::Tree(files) => {
                out.extend(files.filter.as_deref());
                out.extend(files.entries.iter().filter_map(|e| e.note.as_deref()));
            }
            NodeKind::Diff(diff) => out.extend(
                diff.hunks
                    .iter()
                    .flat_map(|h| &h.notes)
                    .map(|n| n.when.as_str()),
            ),
            NodeKind::Stat(stat) => {
                out.push(&stat.label);
                out.push(&stat.value);
                out.extend(stat.note.as_deref());
            }
            NodeKind::Progress(progress) => out.extend(progress.label.as_deref()),
            NodeKind::Badge(badge) => out.push(&badge.text),
            NodeKind::Image(image) => out.push(&image.alt),
            NodeKind::Icon(icon) => out.push(&icon.label),
            NodeKind::Input(input) | NodeKind::Textarea(input) => {
                out.push(&input.label);
                out.extend(input.placeholder.as_deref());
            }
            NodeKind::Select(select) | NodeKind::Segmented(select) => {
                out.push(&select.label);
                out.extend(select.options.iter().map(|o| o.label.as_str()));
            }
            NodeKind::Checkbox(toggle) | NodeKind::Switch(toggle) => out.push(&toggle.label),
            NodeKind::Button(button) => out.push(&button.label),
            NodeKind::ConversationPicker(picker) | NodeKind::UserPicker(picker) => {
                out.push(&picker.label);
            }
            NodeKind::Callout(callout) => {
                out.extend(callout.title.as_deref());
                out.push(&callout.text);
            }
            NodeKind::Empty(empty) => {
                out.push(&empty.title);
                out.extend(empty.text.as_deref());
            }
            NodeKind::Column
            | NodeKind::Row
            | NodeKind::Grid(_)
            | NodeKind::Card
            | NodeKind::Divider
            | NodeKind::Spacer
            | NodeKind::Split(_)
            | NodeKind::Code(_)
            | NodeKind::List(_)
            | NodeKind::Avatar(_)
            | NodeKind::Form
            | NodeKind::Spinner
            | NodeKind::Skeleton => {}
        }
    }
    if let Some(header) = header {
        out.extend(header.badge.iter().map(|b| b.text.as_str()));
        spans(&mut out, &header.subtitle);
        out.extend(header.actions.iter().map(|a| a.label.as_str()));
        for item in &header.menu {
            out.push(&item.label);
            out.extend(item.note.as_deref());
        }
    }
    out
}

/// What the Conversation tab's description draws: the nodes before its
/// divider.
fn markdown_text(tree: &ViewTree) -> Vec<&str> {
    let tabs = tree
        .nodes
        .iter()
        .position(|n| matches!(n.kind, NodeKind::Tabs(_)));
    let conversation = tree
        .nodes
        .iter()
        .position(|n| n.parent.map(|p| p as usize) == tabs)
        .expect("a Conversation tab");
    let end = tree
        .nodes
        .iter()
        .position(|n| {
            n.parent.map(|p| p as usize) == Some(conversation)
                && matches!(n.kind, NodeKind::Divider)
        })
        .expect("a divider under the description");
    drawn_text(&tree.nodes[conversation..end], None)
}

/// The accounts of the fixtures: the plugin names people by login.
const GITHUB_LOGINS: &[&str] = &["atanaka", "mvidal"];

/// What the fixtures draw that the plugin would read from GitHub.
const GITHUB_DATA: &[&str] = &[
    // The pull request.
    "Parla Light and Parla Dark as defaults",
    "northwind/parla",
    "northwind/infra",
    "#385 \u{b7} ",
    " \u{2192} ",
    "design, themes",
    "0.7",
    // Its description and comments.
    "Moves the defaults to Parla Light and Parla Dark.",
    "Darker than the brand orange, but it passes 3:1. Fine by me.",
    "Please update the docs first.",
    // Commits, under their day.
    "2026-03-03",
    "Tune the dark theme contrast",
    "Raise the stacked pane width",
    // Checks, their workflow and steps.
    "clippy",
    "build",
    "lint",
    "test (ubuntu-latest)",
    "CI \u{b7} 2m 10s",
    "CI \u{b7} 1m 4s",
    "Set up job",
    "Run cargo nextest",
    "Upload report",
    // Files.
    "assets/themes/parla.json",
    "crates/settings/src/model.rs",
    "docs/design/README.md",
];

/// The side panel draws "{verb} {when}" beside a name; the window does not.
fn is_panel_remark(catalog: &[(String, String)], text: &str) -> bool {
    catalog
        .iter()
        .filter(|(key, _)| key == "review-commented" || key.ends_with("-verb"))
        .filter_map(|(_, verb)| text.strip_prefix(verb.as_str())?.strip_prefix(' '))
        .any(|when| catalog.iter().any(|(_, m)| is_message(m, when)))
}

/// The trees of the GitHub panel, issue form and window fixtures.
fn github_trees() -> Vec<(&'static str, std::sync::Arc<ViewTree>)> {
    let mut trees = Vec::new();
    for s in scenario::all() {
        let Some(p) = s.plugin_panel else { continue };
        if p.plugin == "GitHub" {
            trees.push((s.name, p.tree.expect("a GitHub panel fixture has a tree")));
        }
    }
    assert!(!trees.is_empty());
    trees.extend([
        ("plugin_issue_form", scenario::plugin_issue_form_tree()),
        (
            "plugin_window_pr_files",
            scenario::plugin_pr_files_tree(false, false),
        ),
        (
            "github_pr_window_conversation",
            scenario::github_pr_window_conversation_tree(),
        ),
        (
            "github_pr_window_files",
            scenario::github_pr_window_files_tree(),
        ),
    ]);
    trees
}

/// A file has one Viewed mark, so its tree row and its diff agree; and a
/// button without an id is drawn disabled, which only the fixtures that mean
/// it may do.
#[test]
fn github_fixtures_have_one_viewed_mark_and_live_buttons() {
    let mut wrong = Vec::new();
    for (name, tree) in github_trees() {
        let files: Vec<_> = tree
            .nodes
            .iter()
            .filter_map(|n| match &n.kind {
                NodeKind::Tree(tree) => Some(&tree.entries),
                _ => None,
            })
            .flatten()
            .filter_map(|e| Some((e.label.as_str(), e.checked?)))
            .collect();
        for node in &tree.nodes {
            match &node.kind {
                NodeKind::Diff(diff) if !files.is_empty() => {
                    let (Some(path), Some(viewed)) = (diff.title.as_deref(), diff.viewed) else {
                        continue;
                    };
                    let row = files
                        .iter()
                        .find(|(label, _)| path == *label || path.ends_with(&format!("/{label}")));
                    if row.map(|(_, checked)| *checked) != Some(viewed) {
                        wrong.push(format!("{name}: {path} viewed {viewed}, tree row {row:?}"));
                    }
                }
                NodeKind::Button(button) if node.id.is_none() && !button.disabled => {
                    wrong.push(format!("{name}: button {:?} has no id", button.label));
                }
                _ => {}
            }
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// What the link preview cards draw that the plugin would read from GitHub.
const GITHUB_CARD_DATA: &[&str] = &[
    "northwind/parla",
    // The pull request and its labels.
    "feat(themes): Parla Light and Parla Dark brand themes as defaults",
    "themes",
    "design",
    "needs-docs",
    // The commit, the run of it and its jobs.
    "fix(themes): darken light focus ring to #E44A14",
    "build",
    "test",
    // The repository and its README.
    "A low-resource desktop chat client",
    "chat",
    "gpui",
    "desktop",
    "Parla",
    "Parla is a chat client that stays light on memory and CPU.",
    "Install",
    "Build it from a checkout:",
    "Licence",
    "MPL-2.0",
];

/// The catalog message `key` with its placeables filled.
fn github_filled(key: &str, args: &[(&str, &str)]) -> String {
    args.iter()
        .fold(github_text(key), |message, (name, value)| {
            message.replace(&format!("{{ ${name} }}"), value)
        })
}

/// The `gh pr checkout <n>` button of the pull request card: the plugin
/// formats it in `strings.rs`, outside its catalog.
fn github_checkout_command(number: &str) -> String {
    let format = "gh pr checkout {number}";
    assert!(
        read("plugins/client/github/src/strings.rs").contains(&format!("format!(\"{format}\")")),
        "the plugin no longer builds {format:?}"
    );
    format.replace("{number}", number)
}

/// What the cards assemble from several messages and their data, as
/// `cards.rs` and `strings.rs` of the plugin do.
fn github_card_text() -> Vec<String> {
    let n = |key: &str, n: &str| github_filled(key, &[("n", n)]);
    let duration = |m: &str, s: &str| github_filled("duration-ms", &[("m", m), ("s", s)]);
    let changes = github_filled(
        "change-stats-in",
        &[
            ("added", "+6"),
            ("removed", "\u{2212}6"),
            ("files", &n("n-files-other", "3")),
        ],
    );
    let committed = github_filled(
        "committed-when",
        &[
            ("author", "mvidal"),
            ("when", &n("n-minutes-ago-other", "4")),
        ],
    );
    let wants = github_filled(
        "wants-to-merge",
        &[("author", "jweber"), ("commits", &n("n-commits-one", "1"))],
    );
    let updated = github_filled("repo-updated", &[("when", &n("n-days-ago-other", "2"))]);
    vec![
        // The pull request.
        "northwind/parla \u{b7} #385".to_string(),
        github_checkout_command("385"),
        format!("{wants} "),
        format!("{} clippy", n("n-failed-one", "1")),
        format!("+142 \u{2212}37 \u{b7} {}", n("n-files-other", "14")),
        // The commit.
        github_filled(
            "repo-commit",
            &[("repo", "northwind/parla"), ("sha", "c41e9b2")],
        ),
        format!("{committed} \u{b7} {changes}"),
        // The run.
        github_filled("run-title", &[("workflow", "ci.yml"), ("number", "2048")]),
        format!("\u{b7} {}", duration("3", "12")),
        format!(" {}", github_filled("on-branch", &[("branch", "")])),
        duration("1", "04"),
        // The file.
        "crates/themes/src/theme.rs \u{b7} L40\u{2013}58".to_string(),
        format!("Rust \u{b7} 7 / {}", n("n-lines-other", "212")),
        // The repository.
        format!(
            "{} \u{b7} {} \u{b7} Rust \u{b7} {updated}",
            n("n-stars-other", "1234"),
            n("n-forks-other", "56"),
        ),
    ]
}

/// The trees of the GitHub link preview card fixtures.
fn github_cards() -> Vec<(String, std::sync::Arc<ViewTree>)> {
    let mut cards = Vec::new();
    for s in scenario::all() {
        for p in &s.plugin_previews {
            if p.plugin != "GitHub" {
                continue;
            }
            match &p.state {
                scenario::PluginPreviewState::Ready(tree) => {
                    cards.push((format!("{} {}", s.name, p.view), tree.clone()));
                }
                scenario::PluginPreviewState::Loading => {}
                scenario::PluginPreviewState::Failed(text) => {
                    panic!("{}: check the GitHub card error {text:?}", s.name)
                }
            }
        }
    }
    assert!(!cards.is_empty());
    cards
}

/// The words of the link preview cards, held to the same rule as the panel's.
#[test]
fn github_card_fixtures_match_the_plugin() {
    let catalog = github_catalog();
    let composed = github_card_text();
    let mut unknown = Vec::new();
    for (name, tree) in github_cards() {
        for text in drawn_text(&tree.nodes, None) {
            let known = catalog.iter().any(|(_, m)| is_message(m, text))
                || GITHUB_CARD_DATA.contains(&text)
                || composed.iter().any(|c| c == text);
            if !known {
                unknown.push(format!("{name}: {text:?}"));
            }
        }
        for node in &tree.nodes {
            if let NodeKind::Avatar(avatar) = &node.kind
                && avatar.name != "jweber"
            {
                unknown.push(format!("{name}: avatar {:?}", avatar.name));
            }
        }
    }
    assert!(
        unknown.is_empty(),
        "text the plugin does not draw:\n{}",
        unknown.join("\n")
    );
}

/// Every word a GitHub panel or window fixture draws is a message of the
/// plugin's `en.ftl` or listed sample data, so one the plugin does not say
/// fails here. Structure is not checked: what is drawn where, in which order,
/// and what is missing still needs reading the plugin's source. The link
/// preview cards have their own test.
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

    let trees = github_trees();
    for (name, tree) in &trees {
        if name.starts_with("plugin_panel") {
            assert!(tree.header.is_some(), "{name}: no header");
            assert_eq!(tab_names(tree), panel, "{name}");
        } else if *name != "plugin_issue_form" {
            assert_eq!(tab_names(tree), window, "{name}");
        }
    }

    let catalog = github_catalog();
    let mut unknown = Vec::new();
    // What the panel says in place of its tree while the plugin loads.
    for s in scenario::all() {
        let Some(p) = s.plugin_panel else { continue };
        if let ("GitHub", scenario::PanelPhase::Loading(text) | scenario::PanelPhase::Slow(text)) =
            (p.plugin, p.phase)
            && !catalog.iter().any(|(_, m)| is_message(m, text))
        {
            unknown.push(format!("{}: {text:?}", s.name));
        }
    }
    for (name, tree) in &trees {
        let drawn = drawn_text(&tree.nodes, tree.header.as_ref());
        // `plugin_panel_markdown` shows a description, which is data as a whole.
        let description = if *name == "plugin_panel_markdown" {
            markdown_text(tree)
        } else {
            Vec::new()
        };
        for text in &drawn {
            let known = catalog.iter().any(|(_, m)| is_message(m, text))
                || GITHUB_DATA.contains(text)
                || description.contains(text)
                || GITHUB_LOGINS.contains(text)
                || is_line_counts(text)
                || name.starts_with("plugin_panel") && is_panel_remark(&catalog, text);
            if !known {
                unknown.push(format!("{name}: {text:?}"));
            }
        }
        for node in &tree.nodes {
            if let NodeKind::Avatar(avatar) = &node.kind
                && !GITHUB_LOGINS.contains(&avatar.name.as_str())
            {
                unknown.push(format!("{name}: avatar {:?}", avatar.name));
            }
        }
        // A reply form says who posts.
        let reply = github_text("reply-label");
        if tree
            .nodes
            .iter()
            .any(|n| matches!(&n.kind, NodeKind::Input(i) if i.label == reply))
            && !drawn.contains(&github_text("posted-as-you").as_str())
        {
            unknown.push(format!("{name}: a reply form without posted-as-you"));
        }
    }
    assert!(
        unknown.is_empty(),
        "text the plugin does not draw:\n{}",
        unknown.join("\n")
    );
    assert!(
        trees
            .iter()
            .any(|(_, t)| drawn_text(&t.nodes, None).contains(&github_text("issue-intro").as_str()))
    );
}
