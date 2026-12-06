//! Pins invariant 7: no provider crate, type or name leaks into the core.
//!
//! Provider code lives under `crates/providers/<codename>/`. Core crates (every
//! other workspace crate, `recon` and `redact` included, except the `parla` binary in
//! `apps/desktop`) neither depend
//! on a provider crate nor name a provider in their sources or tests.

use std::path::{Path, PathBuf};
use std::process::Command;

/// Crates allowed to depend on provider crates (the registry only).
const WIRING: [&str; 2] = ["parla", "parla_web"];
/// Files allowed to name a provider (paths relative to the repository root).
const REGISTRY_FILES: [&str; 1] = ["apps/desktop/src/providers.rs"];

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
    let mut dirs: Vec<PathBuf> = meta["packages"]
        .as_array()
        .expect("packages")
        .iter()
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

fn metadata() -> serde_json::Value {
    let cargo = std::env::var("CARGO").unwrap_or_else(|_| "cargo".into());
    let out = Command::new(cargo)
        .args(["metadata", "--format-version", "1", "--no-deps"])
        .current_dir(env!("CARGO_MANIFEST_DIR"))
        .output()
        .expect("cargo metadata runs");
    assert!(out.status.success(), "cargo metadata failed");
    serde_json::from_slice(&out.stdout).expect("json")
}

fn is_provider_manifest(manifest: &str) -> bool {
    manifest.replace('\\', "/").contains("/crates/providers/")
}

#[test]
fn core_depends_on_no_provider() {
    let meta = metadata();
    let packages = meta["packages"].as_array().expect("packages");
    let provider_names: Vec<&str> = packages
        .iter()
        .filter(|p| is_provider_manifest(p["manifest_path"].as_str().unwrap()))
        .map(|p| p["name"].as_str().unwrap())
        .collect();
    assert!(
        !provider_names.is_empty(),
        "no provider crates under crates/providers/"
    );
    let mut seen_domain = false;
    for pkg in packages {
        let name = pkg["name"].as_str().unwrap();
        if is_provider_manifest(pkg["manifest_path"].as_str().unwrap()) || WIRING.contains(&name) {
            continue;
        }
        seen_domain |= name == "domain";
        for dep in pkg["dependencies"].as_array().expect("deps") {
            let d = dep["name"].as_str().unwrap();
            assert!(
                !provider_names.contains(&d),
                "core crate {name} must not depend on provider crate {d}"
            );
        }
    }
    assert!(seen_domain, "domain package not found in metadata");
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

#[test]
fn core_names_no_provider() {
    // The unofficial notice lives only in the provider catalog, so nothing in
    // core (sources, tests or `i18n/` catalogs) is exempt.
    let root = workspace_root();
    let providers = root.join("crates/providers");
    // Built piecewise so this file does not match itself.
    let brand = ["sl", "ack"].concat();
    let mut needles = vec![brand.clone()];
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
    // The provider folder is named after the brand, so the codename is covered by
    // the brand needle; require the folder to exist so the scan cannot pass vacuously.
    assert!(codenames > 0, "no provider codename found");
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
            if REGISTRY_FILES.contains(&rel.as_str()) {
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
