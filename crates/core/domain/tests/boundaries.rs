//! Pins invariant 7: no provider crate, type or name leaks into the core.
//!
//! Provider code lives under `crates/providers/<codename>/`. Core crates (every
//! other workspace crate, `recon` and `redact` included, except the `parla` binary in
//! `apps/desktop`) neither depend
//! on a provider crate nor name a provider in their sources or tests.
//!
//! What is checked:
//! - the root workspace: the declared dependency graph (`cargo metadata`, normal,
//!   build and dev edges, transitively through workspace crates) never reaches a
//!   provider crate from a core crate, except the pairs in `DEV_ALLOWLIST`;
//! - the other workspaces, by reading their manifests (no cargo, so the
//!   `apps/web/call` upstream checkout is not needed): `apps/web/call` wires the
//!   `native` provider only, the server workspace (`apps/server`,
//!   `crates/server/*`) depends on no provider, desktop or plugin-host crate and
//!   names no third-party provider brand, and `plugins/client` has no path
//!   dependency into `crates/`;
//! - names: no core source, test or catalog names a provider, except the
//!   registry files below.

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::OnceLock;

/// Crates allowed to depend on provider crates (the registry only; `ffi` is the
/// mobile bridge, which wires the providers like the desktop binary).
const WIRING: [&str; 3] = ["parla", "parla_web", "ffi"];
/// Files allowed to name a provider (paths relative to the repository root).
const REGISTRY_FILES: [&str; 2] = [
    "apps/desktop/src/providers.rs",
    // The mobile bridge's registry: the services the native apps offer at sign-in.
    "crates/mobile/ffi/src/providers.rs",
];
/// Catalogs allowed to name a provider (paths relative to the repository
/// root): the mobile bridge's strings are keyed by provider id
/// (`mobile-provider-<id>-description`), so they sit with its registry.
const REGISTRY_CATALOGS: [&str; 1] = ["crates/mobile/ffi/i18n/"];

fn workspace_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../..")
        .canonicalize()
        .expect("workspace root")
}

/// Directories of the workspace crates that are not provider crates, read from
/// `cargo metadata` so the scan follows the real workspace layout.
fn core_crate_dirs() -> Vec<PathBuf> {
    let meta = metadata();
    let members: Vec<&str> = meta["workspace_members"]
        .as_array()
        .expect("workspace_members")
        .iter()
        .map(|m| m.as_str().unwrap())
        .collect();
    let mut dirs: Vec<PathBuf> = meta["packages"]
        .as_array()
        .expect("packages")
        .iter()
        .filter(|p| members.contains(&p["id"].as_str().unwrap()))
        .map(|p| p["manifest_path"].as_str().unwrap())
        .filter(|m| !is_provider_manifest(m))
        .map(|m| Path::new(m).parent().expect("crate dir").to_path_buf())
        .collect();
    dirs.sort();
    assert!(
        dirs.iter().any(|d| d.ends_with("apps/desktop")),
        "apps/desktop is not among the scanned crates: {dirs:?}"
    );
    dirs
}

/// The workspace members and their declared dependencies, read once and shared
/// by the tests in this file. `--no-deps` needs no registry crate on disk (a
/// resolved graph wants every platform's crates downloaded, which a CI runner
/// does not have); the walk only follows edges between workspace crates, and
/// those are all in the members' own dependency lists.
fn metadata() -> &'static serde_json::Value {
    static META: OnceLock<serde_json::Value> = OnceLock::new();
    META.get_or_init(|| {
        let cargo = std::env::var("CARGO").unwrap_or_else(|_| "cargo".into());
        let out = Command::new(cargo)
            .args([
                "metadata",
                "--format-version",
                "1",
                "--no-deps",
                "--offline",
            ])
            .current_dir(env!("CARGO_MANIFEST_DIR"))
            .output()
            .expect("cargo metadata runs");
        assert!(
            out.status.success(),
            "cargo metadata failed: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        serde_json::from_slice(&out.stdout).expect("json")
    })
}

fn is_provider_manifest(manifest: &str) -> bool {
    manifest.replace('\\', "/").contains("/crates/providers/")
}

/// Dev-dependency edges a core crate may keep on a wiring crate, as
/// (crate, dev-dependency). Every entry needs a reason.
const DEV_ALLOWLIST: [(&str, &str); 1] = [
    // The visual tests render the app's own views (`parla::catalog()`,
    // `parla::offline_banner`, ...) and these live in the `parla` binary crate,
    // which wires the providers. Moving them to apps/desktop is not a small
    // mechanical move. The edge is dev-only, so no shipped crate sees it.
    ("ui_testing", "parla"),
];

/// Edges of one workspace crate: (dependency name, is a dev-only edge).
type Graph = BTreeMap<String, Vec<(String, bool)>>;

fn resolved_graph() -> (Graph, BTreeSet<String>, BTreeSet<String>) {
    let meta = metadata();
    let members: BTreeSet<&str> = meta["workspace_members"]
        .as_array()
        .expect("workspace_members")
        .iter()
        .map(|m| m.as_str().unwrap())
        .collect();
    let mut providers = BTreeSet::new();
    let mut workspace = BTreeSet::new();
    for p in meta["packages"].as_array().unwrap() {
        if !members.contains(p["id"].as_str().unwrap()) {
            continue;
        }
        let name = p["name"].as_str().unwrap().to_string();
        if is_provider_manifest(p["manifest_path"].as_str().unwrap()) {
            providers.insert(name.clone());
        }
        workspace.insert(name);
    }
    let mut graph = Graph::new();
    for p in meta["packages"].as_array().unwrap() {
        if !members.contains(p["id"].as_str().unwrap()) {
            continue;
        }
        let edges = graph
            .entry(p["name"].as_str().unwrap().to_string())
            .or_default();
        for dep in p["dependencies"].as_array().expect("dependencies") {
            // Workspace crates are path dependencies; `name` is the package name
            // even when the dependency is renamed. Optional edges count too.
            let target = dep["name"].as_str().unwrap();
            if dep["path"].is_null() || !workspace.contains(target) {
                continue;
            }
            // `kind` is null for a normal edge, "build" or "dev" otherwise.
            edges.push((target.to_string(), dep["kind"].as_str() == Some("dev")));
        }
    }
    (graph, providers, workspace)
}

/// The path `start -> ... -> provider` if a provider crate is reachable from
/// `start`. Dev edges are followed from `start` only (a dependency's own dev
/// dependencies are never built for it); `DEV_ALLOWLIST` pairs are skipped.
fn provider_path(
    graph: &Graph,
    providers: &BTreeSet<String>,
    start: &str,
    allow: &[(&str, &str)],
) -> Option<Vec<String>> {
    let mut prev: BTreeMap<String, String> = BTreeMap::new();
    let mut seen = BTreeSet::from([start.to_string()]);
    let mut queue = VecDeque::from([start.to_string()]);
    while let Some(cur) = queue.pop_front() {
        for (next, dev) in graph.get(&cur).into_iter().flatten() {
            if *dev && cur != start {
                continue;
            }
            if *dev && allow.contains(&(start, next.as_str())) {
                continue;
            }
            if !seen.insert(next.clone()) {
                continue;
            }
            prev.insert(next.clone(), cur.clone());
            if providers.contains(next) {
                let mut path = vec![next.clone()];
                let mut at = next;
                while let Some(p) = prev.get(at) {
                    path.push(p.clone());
                    at = p;
                }
                path.reverse();
                return Some(path);
            }
            // A wiring crate is allowed to reach providers, so it is a leaf
            // for the walk only when it is reached; the check below does not
            // start from it. Reaching it from a core crate is still a leak.
            queue.push_back(next.clone());
        }
    }
    None
}

#[test]
fn core_depends_on_no_provider() {
    let (graph, providers, workspace) = resolved_graph();
    assert!(
        !providers.is_empty(),
        "no provider crates under crates/providers/"
    );
    assert!(
        workspace.contains("domain"),
        "domain package not found in metadata"
    );
    for (krate, dep) in DEV_ALLOWLIST {
        assert!(
            graph
                .get(krate)
                .is_some_and(|e| e.iter().any(|(d, dev)| d == dep && *dev)),
            "stale DEV_ALLOWLIST entry ({krate}, {dep}): no such dev-dependency"
        );
    }
    let mut checked = 0;
    for name in &workspace {
        if providers.contains(name) || WIRING.contains(&name.as_str()) {
            continue;
        }
        checked += 1;
        if let Some(path) = provider_path(&graph, &providers, name, &DEV_ALLOWLIST) {
            panic!(
                "core crate {name} reaches a provider crate: {}",
                path.join(" -> ")
            );
        }
    }
    assert!(checked > 20, "checked only {checked} core crates");
}

fn rust_and_data_files(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries {
        let path = entry.unwrap().path();
        if path.is_dir() {
            rust_and_data_files(&path, out);
        } else {
            out.push(path);
        }
    }
}

/// Provider folders whose name is an ordinary word core legitimately uses.
const GENERIC_CODENAMES: [&str; 1] = ["native"];

/// Lowercase needles for third-party provider brands: the brand itself and every
/// provider folder name, except generic codenames.
fn provider_needles(root: &Path) -> Vec<String> {
    let providers = root.join("crates/providers");
    // Built piecewise so this file does not match itself.
    let brand = ["sl", "ack"].concat();
    let mut needles = vec![brand];
    let mut codenames = 0;
    for entry in std::fs::read_dir(&providers).expect("crates/providers") {
        let entry = entry.unwrap();
        if entry.path().is_dir() {
            codenames += 1;
            let name = entry.file_name().to_string_lossy().to_lowercase();
            // Parla's own server provider is codenamed with a plain word that
            // core uses for the in-process call surface (`NativeCallJoin`,
            // `join_with: native`); only third-party brands are needles.
            if GENERIC_CODENAMES.contains(&name.as_str()) {
                continue;
            }
            if !needles.contains(&name) {
                needles.push(name);
            }
        }
    }
    assert!(codenames > 0, "no provider codename found");
    needles
}

#[test]
fn core_names_no_provider() {
    // The unofficial notice lives only in the provider catalog, so nothing in
    // core (sources, tests or `i18n/` catalogs) is exempt.
    let root = workspace_root();
    let providers = root.join("crates/providers");
    let needles = provider_needles(&root);
    // The provider folder is named after the brand, so the codename is covered by
    // the brand needle; require the folder to exist so the scan cannot pass vacuously.
    let brand = ["sl", "ack"].concat();
    assert!(
        providers.join(&brand).is_dir(),
        "expected the provider folder crates/providers/{brand}"
    );
    let mut checked = 0;
    let mut checked_app = 0;
    for krate in core_crate_dirs() {
        let mut files = Vec::new();
        rust_and_data_files(&krate.join("src"), &mut files);
        rust_and_data_files(&krate.join("tests"), &mut files);
        rust_and_data_files(&krate.join("i18n"), &mut files);
        for file in files {
            let rel = file
                .strip_prefix(&root)
                .unwrap()
                .to_string_lossy()
                .replace('\\', "/");
            if REGISTRY_FILES.contains(&rel.as_str())
                || REGISTRY_CATALOGS.iter().any(|dir| rel.starts_with(dir))
            {
                continue;
            }
            let Ok(text) = std::fs::read_to_string(&file) else {
                continue;
            };
            checked += 1;
            checked_app += usize::from(rel.starts_with("apps/desktop/"));
            let lower = text.to_lowercase();
            for needle in &needles {
                assert!(
                    !lower.contains(needle.as_str()),
                    "{rel} names a provider: {needle}"
                );
            }
        }
    }
    assert!(checked > 10, "scanned only {checked} files");
    assert!(
        checked_app > 10,
        "scanned only {checked_app} files in apps/desktop"
    );
}

/// Core catalogs (`<crate>/i18n/*.ftl`) name no provider: provider text,
/// including the unofficial notice, lives in the provider's own catalog.
#[test]
fn core_catalogs_name_no_provider() {
    let brand = ["sl", "ack"].concat();
    let mut seen = 0;
    let mut seen_app = 0;
    for krate in core_crate_dirs() {
        let mut files = Vec::new();
        rust_and_data_files(&krate.join("i18n"), &mut files);
        for file in files
            .iter()
            .filter(|f| f.extension().is_some_and(|e| e == "ftl"))
        {
            let rel = file
                .strip_prefix(workspace_root())
                .unwrap()
                .to_string_lossy()
                .replace('\\', "/");
            if REGISTRY_CATALOGS.iter().any(|dir| rel.starts_with(dir)) {
                continue;
            }
            seen += 1;
            seen_app += usize::from(file.starts_with(workspace_root().join("apps/desktop")));
            let text = std::fs::read_to_string(file).unwrap().to_lowercase();
            assert!(
                !text.contains(&brand),
                "{} names a provider",
                file.display()
            );
        }
    }
    // Core crates with catalogs: components, domain, i18n, parla, three locales each.
    assert!(seen >= 12, "scanned only {seen} catalog files");
    assert!(
        seen_app > 0,
        "found no catalog files under apps/desktop/i18n"
    );
}

// ---------------------------------------------------------------------------
// The workspaces outside the root one are not visible to `cargo metadata` here
// (`apps/web/call` needs its fetched upstream checkout), so their manifests are
// parsed and their `path` dependencies followed.
// ---------------------------------------------------------------------------

/// Every `Cargo.toml` under `dir`, skipping build output and fetched sources.
fn manifests_under(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries {
        let path = entry.unwrap().path();
        let name = path.file_name().unwrap().to_string_lossy().into_owned();
        if path.is_dir() {
            if !matches!(
                name.as_str(),
                "target" | "node_modules" | ".upstream" | ".git"
            ) {
                manifests_under(&path, out);
            }
        } else if name == "Cargo.toml" {
            out.push(path);
        }
    }
}

/// Lexically resolve `..` and `.` (the target may not exist).
fn normalize(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for c in path.components() {
        match c {
            std::path::Component::ParentDir => {
                out.pop();
            }
            std::path::Component::CurDir => {}
            other => out.push(other),
        }
    }
    out
}

/// Collect `path = ...` entries of every dependency table, at any nesting
/// (`[dependencies]`, `[target.*.dependencies]`, `[workspace.dependencies]`, ...).
fn collect_path_deps(value: &toml::Value, in_deps: bool, out: &mut Vec<(String, String)>) {
    let Some(table) = value.as_table() else {
        return;
    };
    for (key, v) in table {
        let is_deps = key.ends_with("dependencies");
        if in_deps {
            if let Some(path) = v.get("path").and_then(|p| p.as_str()) {
                out.push((key.clone(), path.to_string()));
            }
        } else {
            collect_path_deps(v, is_deps, out);
        }
    }
}

/// (manifest path relative to the root, dependency name, target dir relative to the root).
fn path_deps(root: &Path, manifest: &Path) -> Vec<(String, String, String)> {
    let text = std::fs::read_to_string(manifest).unwrap();
    let doc: toml::Value = toml::from_str(&text)
        .unwrap_or_else(|e| panic!("{} does not parse: {e}", manifest.display()));
    let mut raw = Vec::new();
    collect_path_deps(&doc, false, &mut raw);
    let rel = |p: &Path| {
        p.strip_prefix(root)
            .unwrap()
            .to_string_lossy()
            .replace('\\', "/")
    };
    raw.into_iter()
        .map(|(name, path)| {
            let target = normalize(&manifest.parent().unwrap().join(path));
            (rel(manifest), name, rel(&target))
        })
        .collect()
}

fn manifests_of(root: &Path, dirs: &[&str]) -> Vec<PathBuf> {
    let mut found = Vec::new();
    for d in dirs {
        manifests_under(&root.join(d), &mut found);
    }
    found.sort();
    found
}

/// `apps/web/call` wires the `native` provider only.
#[test]
fn web_call_wires_only_the_native_provider() {
    let root = workspace_root();
    let manifest = root.join("apps/web/call/Cargo.toml");
    let deps = path_deps(&root, &manifest);
    let mut providers = 0;
    for (m, name, target) in &deps {
        if target.starts_with("crates/providers/") {
            providers += 1;
            assert!(
                target.starts_with("crates/providers/native/"),
                "{m} depends on {name} ({target}); apps/web/call may wire only crates/providers/native/"
            );
        }
    }
    // Not vacuous: the module does wire native crates today.
    assert!(
        providers >= 2,
        "found only {providers} provider path deps in {}",
        manifest.display()
    );
}

/// Path dependencies the server workspace must not have.
const SERVER_FORBIDDEN: [&str; 3] = ["crates/providers/", "crates/desktop/", "crates/plugins/"];

fn server_manifests(root: &Path) -> Vec<PathBuf> {
    let mut found = vec![root.join("apps/server/Cargo.toml")];
    found.extend(manifests_of(root, &["crates/server"]));
    found
}

#[test]
fn server_depends_on_no_provider_desktop_or_plugin_host() {
    let root = workspace_root();
    let manifests = server_manifests(&root);
    // apps/server, crates/server/ext, crates/server/conformance.
    assert!(manifests.len() >= 3, "found only {manifests:?}");
    let mut counted = 0;
    for manifest in &manifests {
        for (m, name, target) in path_deps(&root, manifest) {
            counted += 1;
            for forbidden in SERVER_FORBIDDEN {
                assert!(
                    !target.starts_with(forbidden),
                    "{m} depends on {name} ({target}); the server must not depend on {forbidden}"
                );
            }
        }
    }
    assert!(
        counted >= 4,
        "counted only {counted} server path dependencies"
    );
}

/// Server files allowed to name a third-party provider brand, as paths relative
/// to the repository root. Every entry needs a reason.
const SERVER_BRAND_ALLOWLIST: [&str; 0] = [];

#[test]
fn server_names_no_third_party_provider() {
    let root = workspace_root();
    let needles = provider_needles(&root);
    let mut checked = 0;
    for manifest in server_manifests(&root) {
        let dir = manifest.parent().unwrap();
        let mut files = vec![manifest.clone()];
        rust_and_data_files(&dir.join("src"), &mut files);
        rust_and_data_files(&dir.join("tests"), &mut files);
        let mut hits = Vec::new();
        for file in files {
            let rel = file
                .strip_prefix(&root)
                .unwrap()
                .to_string_lossy()
                .replace('\\', "/");
            if SERVER_BRAND_ALLOWLIST.contains(&rel.as_str()) {
                continue;
            }
            let Ok(text) = std::fs::read_to_string(&file) else {
                continue;
            };
            checked += 1;
            for (i, line) in text.lines().enumerate() {
                let lower = line.to_lowercase();
                for needle in &needles {
                    if lower.contains(needle.as_str()) {
                        hits.push(format!("{rel}:{} names a provider: {needle}", i + 1));
                    }
                }
            }
        }
        assert!(
            hits.is_empty(),
            "server names a provider:\n{}",
            hits.join("\n")
        );
    }
    assert!(checked > 10, "scanned only {checked} server files");
}

/// Client plugins are guests built for wasm32; they read the WIT by relative
/// path and never link a workspace crate.
#[test]
fn client_plugins_depend_on_no_repository_crate() {
    let root = workspace_root();
    let manifests = manifests_of(&root, &["plugins/client"]);
    // The workspace root plus sdk-rust, examples, test guests and the plugins.
    assert!(
        manifests.len() >= 6,
        "found only {} plugin manifests",
        manifests.len()
    );
    for manifest in &manifests {
        for (m, name, target) in path_deps(&root, manifest) {
            assert!(
                !target.starts_with("crates/") && !target.starts_with("apps/"),
                "{m} depends on {name} ({target}); plugins/client crates must not path-depend into the host"
            );
        }
    }
}

/// The reachability walk itself, on a synthetic graph, so a transitive leak is
/// proven to be found without depending on the repository layout.
#[test]
fn provider_walk_finds_transitive_and_dev_leaks() {
    let mut g = Graph::new();
    let edge = |to: &str, dev: bool| (to.to_string(), dev);
    g.insert("core".into(), vec![edge("mid", false)]);
    g.insert("mid".into(), vec![edge("wiring", false)]);
    g.insert("wiring".into(), vec![edge("prov", false)]);
    g.insert("test_only".into(), vec![edge("wiring", true)]);
    g.insert("clean".into(), vec![edge("domain", false)]);
    // A dependency's own dev edge is not part of the graph a crate builds.
    g.insert("user".into(), vec![edge("lib", false)]);
    g.insert("lib".into(), vec![edge("prov", true)]);
    let providers = BTreeSet::from(["prov".to_string()]);
    let path = |s: &str, allow: &[(&str, &str)]| provider_path(&g, &providers, s, allow);
    assert_eq!(
        path("core", &[]).unwrap().join(" -> "),
        "core -> mid -> wiring -> prov"
    );
    assert!(path("test_only", &[]).is_some());
    assert!(path("test_only", &[("test_only", "wiring")]).is_none());
    assert!(path("clean", &[]).is_none());
    assert!(path("user", &[]).is_none());
}

/// Provider crates that still compile GPUI, with the reason. Shrink-only: a
/// provider that reaches GPUI and is not listed fails the test, and so does a
/// listed provider that no longer does (remove its entry in the same change).
/// The goal is an empty list: providers talk to the host through neutral
/// interfaces and never link the UI toolkit.
fn gpui_allowlist() -> Vec<(String, &'static str)> {
    Vec::new()
}

/// Packages that are the UI toolkit (the `gpui` dependency is the renamed
/// `gpui-fast`; `gpui-base` and the platform crates build on it).
const GPUI_PACKAGES: [&str; 4] = [
    "gpui-fast",
    "gpui-base",
    "gpui-fast-platform",
    "gpui-fast-web",
];

/// The features a dependency edge switches on in `krate`: the features it
/// lists plus the default set when it asks for it.
fn enabled_features(pkg: &serde_json::Value, requested: &BTreeSet<String>) -> BTreeSet<String> {
    let map = pkg["features"].as_object().expect("features");
    let mut on: BTreeSet<String> = BTreeSet::new();
    let mut todo: Vec<String> = requested.iter().cloned().collect();
    while let Some(f) = todo.pop() {
        if !on.insert(f.clone()) {
            continue;
        }
        if let Some(items) = map.get(&f).and_then(|v| v.as_array()) {
            for item in items {
                let item = item.as_str().unwrap();
                // `dep:x` and `x/feat` switch the dependency on; `x` may be a
                // feature or an optional dependency (the implicit feature).
                if let Some(d) = item.strip_prefix("dep:") {
                    on.insert(format!("dep:{d}"));
                } else if let Some((d, _)) = item.split_once('/') {
                    on.insert(format!("dep:{}", d.trim_end_matches('?')));
                } else {
                    todo.push(item.to_string());
                }
            }
        }
    }
    on
}

/// For every provider crate: the path to the UI toolkit through normal
/// dependencies (build and dev edges are not linked into the shipped crate),
/// following only the optional dependencies the requested features enable.
/// With `root_dev_and_build` the start crate's own dev and build dependencies
/// count too (its tests and build script compile them); beyond the first hop
/// only normal edges are followed, since a dependency's dev edges are not built.
fn gpui_path(start: &str, root_dev_and_build: bool) -> Option<Vec<String>> {
    let meta = metadata();
    let members: BTreeSet<&str> = meta["workspace_members"]
        .as_array()
        .unwrap()
        .iter()
        .map(|m| m.as_str().unwrap())
        .collect();
    let pkgs: BTreeMap<&str, &serde_json::Value> = meta["packages"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|p| members.contains(p["id"].as_str().unwrap()))
        .map(|p| (p["name"].as_str().unwrap(), p))
        .collect();
    // (crate, requested features) states, with the path that reached them.
    let default: BTreeSet<String> = BTreeSet::from(["default".to_string()]);
    let mut seen: BTreeSet<(String, BTreeSet<String>)> = BTreeSet::new();
    let mut queue = VecDeque::from([(start.to_string(), default, vec![start.to_string()])]);
    while let Some((cur, requested, path)) = queue.pop_front() {
        if !seen.insert((cur.clone(), requested.clone())) {
            continue;
        }
        let pkg = pkgs[cur.as_str()];
        let on = enabled_features(pkg, &requested);
        for dep in pkg["dependencies"].as_array().unwrap() {
            if !dep["kind"].is_null() && !(root_dev_and_build && cur == start) {
                continue;
            }
            let name = dep["name"].as_str().unwrap();
            let key = dep["rename"].as_str().unwrap_or(name);
            if dep["optional"].as_bool() == Some(true)
                && !on.contains(&format!("dep:{key}"))
                && !on.contains(key)
            {
                continue;
            }
            let mut next_path = path.clone();
            next_path.push(name.to_string());
            if GPUI_PACKAGES.contains(&name) {
                return Some(next_path);
            }
            if !pkgs.contains_key(name) {
                continue;
            }
            // Features the parent passes down (`dep/feat`, `dep?/feat`).
            let mut want: BTreeSet<String> = dep["features"]
                .as_array()
                .unwrap()
                .iter()
                .map(|f| f.as_str().unwrap().to_string())
                .collect();
            for f in &on {
                if let Some(items) = pkg["features"][f].as_array() {
                    for item in items.iter().filter_map(|i| i.as_str()) {
                        if let Some((d, feat)) = item.split_once('/')
                            && d.trim_end_matches('?') == key
                        {
                            want.insert(feat.to_string());
                        }
                    }
                }
            }
            if dep["uses_default_features"].as_bool() != Some(false) {
                want.insert("default".to_string());
            }
            queue.push_back((name.to_string(), want, next_path));
        }
    }
    None
}

#[test]
fn providers_do_not_compile_gpui_except_the_listed() {
    let (_, providers, _) = resolved_graph();
    let allowlist = gpui_allowlist();
    let listed: BTreeSet<&str> = allowlist.iter().map(|(n, _)| n.as_str()).collect();
    let mut offenders: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for name in &providers {
        if let Some(path) = gpui_path(name, false) {
            offenders.insert(name.clone(), path);
        }
    }
    for (name, path) in &offenders {
        assert!(
            listed.contains(name.as_str()),
            "provider crate {name} compiles GPUI: {}. Providers must not depend on the UI toolkit; \
             talk to the host through a neutral interface instead",
            path.join(" -> ")
        );
    }
    for (name, reason) in &allowlist {
        assert!(
            !reason.is_empty(),
            "GPUI_ALLOWLIST entry {name} needs a reason"
        );
        assert!(
            providers.contains(name),
            "stale GPUI_ALLOWLIST entry {name}: no such provider crate"
        );
        assert!(
            offenders.contains_key(name),
            "stale GPUI_ALLOWLIST entry {name}: it no longer compiles GPUI, remove the entry"
        );
    }
}

/// Provider crates that may depend on a `crates/tools/` crate: bin-only crates
/// (no library target), as (crate, reason). Every entry needs a reason.
const TOOLS_ALLOWLIST: [(&str, &str); 1] = [(
    // Built piecewise so this file names no provider.
    concat!("sl", "ack_recon"),
    "bin-only CLI that wires the provider-neutral recon tool with the provider's rules; no crate depends on it",
)];

#[test]
fn provider_libraries_do_not_depend_on_tools() {
    let meta = metadata();
    let members: BTreeSet<&str> = meta["workspace_members"]
        .as_array()
        .expect("workspace_members")
        .iter()
        .map(|m| m.as_str().unwrap())
        .collect();
    let mut tools = BTreeSet::new();
    for p in meta["packages"].as_array().unwrap() {
        if members.contains(p["id"].as_str().unwrap())
            && p["manifest_path"]
                .as_str()
                .unwrap()
                .replace('\\', "/")
                .contains("/crates/tools/")
        {
            tools.insert(p["name"].as_str().unwrap().to_string());
        }
    }
    assert!(!tools.is_empty(), "no crates under crates/tools/");
    let mut with_tool_dep = BTreeSet::new();
    for p in meta["packages"].as_array().unwrap() {
        if !members.contains(p["id"].as_str().unwrap())
            || !is_provider_manifest(p["manifest_path"].as_str().unwrap())
        {
            continue;
        }
        let name = p["name"].as_str().unwrap();
        let is_lib = p["targets"].as_array().unwrap().iter().any(|t| {
            t["kind"].as_array().unwrap().iter().any(|k| {
                matches!(
                    k.as_str(),
                    Some("lib" | "rlib" | "cdylib" | "dylib" | "staticlib" | "proc-macro")
                )
            })
        });
        for dep in p["dependencies"].as_array().unwrap() {
            let target = dep["name"].as_str().unwrap();
            if dep["path"].is_null() || !tools.contains(target) {
                continue;
            }
            with_tool_dep.insert(name.to_string());
            assert!(
                !is_lib,
                "provider library {name} depends on tool crate {target} (kind {:?}); \
                 move the tool wiring into a bin-only crate",
                dep["kind"]
            );
            assert!(
                TOOLS_ALLOWLIST.iter().any(|(n, _)| *n == name),
                "provider crate {name} depends on tool crate {target} but is not in TOOLS_ALLOWLIST"
            );
        }
    }
    for (name, reason) in TOOLS_ALLOWLIST {
        assert!(
            !reason.is_empty(),
            "TOOLS_ALLOWLIST entry {name} needs a reason"
        );
        assert!(
            with_tool_dep.contains(name),
            "stale TOOLS_ALLOWLIST entry {name}: it no longer depends on a tool crate"
        );
    }
}

/// Provider tests do not compile GPUI either: no provider reaches the UI
/// toolkit through its normal, dev or build dependencies.
#[test]
fn provider_tests_compile_no_gpui() {
    let (_, providers, _) = resolved_graph();
    for name in &providers {
        if let Some(path) = gpui_path(name, true) {
            panic!(
                "provider crate {name} compiles GPUI in its tests or build: {}",
                path.join(" -> ")
            );
        }
    }
}

/// Provider tests and examples do not compile GPUI either: no provider
/// manifest names the UI toolkit or the GPUI sign-in adapter in any dependency
/// section, dev and build included (a provider auth crate kept GPUI dev-dependencies for
/// two manual probe examples, now removed).
#[test]
fn provider_manifests_name_no_gpui_in_any_dependency_section() {
    let meta = metadata();
    let mut offenders = Vec::new();
    for p in meta["packages"].as_array().expect("packages") {
        if !is_provider_manifest(p["manifest_path"].as_str().unwrap()) {
            continue;
        }
        for d in p["dependencies"].as_array().expect("dependencies") {
            let name = d["name"].as_str().unwrap();
            let local = d["rename"].as_str().unwrap_or(name);
            if ["gpui", "gpui_platform", "sign_in_api"].contains(&local)
                || GPUI_PACKAGES.contains(&name)
            {
                offenders.push(format!("{} -> {local}", p["name"].as_str().unwrap()));
            }
        }
    }
    assert!(
        offenders.is_empty(),
        "provider crates depend on GPUI: {offenders:?}"
    );
}
