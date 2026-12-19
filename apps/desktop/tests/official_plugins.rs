//! The official GIF plugin catalog, independent of whether a release has
//! built its packages: the hosts it advertises are the manifest's, and the
//! package metadata embedded at build time matches the index it came from.
//!
//! The packages and the wasm are built by `mise run client-plugins:build` and
//! `mise run client-plugins:package`; the wasm checks skip without the former.

use std::path::PathBuf;
use std::process::Command;

use client_plugin_host::cache::PRECOMPILE_SUBCOMMAND;
use client_plugin_host::manifest::{ManifestSource, parse};
use parla::plugins::official;
use parla::settings_window::{github_exec_lines, github_pattern_lines};
use wasmparser::{ComponentExternalKind, Parser, Payload};

fn repo_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .expect("repo root")
}

fn plugin_manifest(id: &str) -> client_plugin_host::manifest::Manifest {
    let path = repo_root()
        .join("plugins/client")
        .join(id)
        .join("plugin.toml");
    let src = std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{e}"));
    parse(&src, ManifestSource::Package).unwrap_or_else(|e| panic!("{id}: {e}"))
}

#[test]
fn the_catalog_names_one_provider_each_with_its_manifest_hosts() {
    for id in ["giphy", "klipy"] {
        let o = official::get(id).unwrap_or_else(|| panic!("{id} is official"));
        assert_eq!(o.id, id);
        let manifest = plugin_manifest(id);
        assert_eq!(manifest.id.as_str(), id);
        assert_eq!(
            manifest.contributions.media_providers.len(),
            1,
            "{id}: one media provider"
        );
        assert_eq!(manifest.contributions.media_providers[0].id, id);
        let hosts: Vec<String> = manifest
            .capabilities
            .network
            .iter()
            .map(|h| h.as_str().to_owned())
            .collect();
        assert_eq!(o.hosts, hosts.as_slice(), "{id}: catalog hosts");
        assert!(o.key_url.is_some_and(|u| u.starts_with("https://")), "{id}");
        assert!(o.title == "GIPHY" || o.title == "KLIPY", "{id}");
        assert_eq!(o.description_key, "picker-description", "{id}");
        let catalog = client_plugin_host::i18n::catalog(id).expect("plugin catalog");
        assert!(
            catalog
                .source("en")
                .is_some_and(|source| source.contains(o.description_key)),
            "{id}: the description lives in the plugin's own catalog"
        );
    }
    assert!(official::get("nope").is_none());
}

/// The renderer's catalog card describes the packaged manifest: its network
/// hosts and URL patterns, but no API key or local program.
#[test]
fn the_github_card_matches_its_manifest() {
    let o = official::get("github").expect("renderer plugin");
    assert_eq!(o.kind, official::OfficialKind::Renderer);
    assert!(o.key_url.is_none());
    assert_eq!(
        o.hosts,
        ["api.github.com", "github.com", "raw.githubusercontent.com"]
    );
    let manifest = plugin_manifest("github");
    assert!(manifest.capabilities.exec.is_empty());
    let hosts: Vec<&str> = manifest
        .capabilities
        .network
        .iter()
        .map(|host| host.as_str())
        .collect();
    assert_eq!(
        hosts,
        ["api.github.com", "github.com", "raw.githubusercontent.com"]
    );
    assert_eq!(manifest.contributions.media_providers.len(), 0);
    assert_eq!(manifest.contributions.renderers.len(), 1);
    let catalog_manifest = official::manifest("github").expect("catalog manifest");
    assert!(github_exec_lines(&catalog_manifest).is_empty());

    let patterns: Vec<&str> = manifest.contributions.renderers[0]
        .patterns
        .iter()
        .map(String::as_str)
        .collect();
    let card_patterns = github_pattern_lines(&catalog_manifest);
    for pattern in patterns {
        assert!(
            card_patterns.iter().any(|line| {
                line == pattern
                    || (pattern.starts_with("github.com/*/*/blob/")
                        && line == "github.com/*/*/blob/*")
                    || (pattern.starts_with("gist.github.com/") && line == "gist.github.com/*")
            }),
            "{pattern} is shown on the card"
        );
    }
}

/// The Linear catalog entry matches its manifest: hosts, no key, no program,
/// one renderer, and a description in the plugin's own catalog.
#[test]
fn the_linear_card_matches_its_manifest() {
    let o = official::get("linear").expect("renderer plugin");
    assert_eq!(o.kind, official::OfficialKind::Renderer);
    assert_eq!(o.title, "Linear");
    assert!(o.key_url.is_none());
    assert_eq!(o.hosts, ["api.linear.app", "linear.app"]);
    let manifest = plugin_manifest("linear");
    assert!(manifest.capabilities.exec.is_empty());
    let hosts: Vec<&str> = manifest
        .capabilities
        .network
        .iter()
        .map(|host| host.as_str())
        .collect();
    assert_eq!(hosts, o.hosts);
    assert_eq!(manifest.contributions.media_providers.len(), 0);
    assert_eq!(manifest.contributions.renderers.len(), 1);
    let catalog = client_plugin_host::i18n::catalog("linear").expect("plugin catalog");
    assert!(catalog.source("en").is_some_and(|s| s.contains("about =")));
}

/// The Notion catalog entry matches its manifest: hosts, no key, no program,
/// one renderer, and a description in the plugin's own catalog.
#[test]
fn the_notion_card_matches_its_manifest() {
    let o = official::get("notion").expect("renderer plugin");
    assert_eq!(o.kind, official::OfficialKind::Renderer);
    assert_eq!(o.title, "Notion");
    assert!(o.key_url.is_none());
    assert_eq!(o.hosts, ["api.notion.com", "www.notion.so"]);
    let manifest = plugin_manifest("notion");
    assert!(manifest.capabilities.exec.is_empty());
    let hosts: Vec<&str> = manifest
        .capabilities
        .network
        .iter()
        .map(|host| host.as_str())
        .collect();
    assert_eq!(hosts, o.hosts);
    assert_eq!(manifest.contributions.media_providers.len(), 0);
    assert_eq!(manifest.contributions.renderers.len(), 1);
    let catalog = client_plugin_host::i18n::catalog("notion").expect("plugin catalog");
    assert!(catalog.source("en").is_some_and(|s| s.contains("about =")));
}

/// The packer's local index (what a debug build reads through
/// `PARLA_OFFICIAL_CLIENT_PLUGINS_DIR`) lists each official plugin at its
/// catalog manifest's version, with the file it wrote and that file's digest.
#[test]
fn local_packages_index_matches_the_catalog() {
    let dir = repo_root().join("target/plugins/packages");
    let Ok(bytes) = std::fs::read(dir.join("index.json")) else {
        eprintln!("skipped: no local packages; run `mise run client-plugins:package`");
        return;
    };
    let entries = parla::plugins::index::parse_local(&bytes);
    for o in official::all() {
        let Some(entry) = entries.iter().find(|e| e.id == o.id) else {
            eprintln!("skipped: {} is not in the local packages", o.id);
            continue;
        };
        let version = plugin_manifest(o.id).version.to_string();
        assert_eq!(entry.version.to_string(), version, "{}", o.id);
        assert_eq!(
            entry.file,
            format!("{}-{version}.parlaclientplugin", o.id),
            "{}",
            o.id
        );
        let Ok(package) = std::fs::read(dir.join(&entry.file)) else {
            continue;
        };
        let sha: [u8; 32] = <sha2::Sha256 as sha2::Digest>::digest(&package).into();
        assert_eq!(sha, entry.sha256, "{}", o.id);
    }
}

/// The app binary's hidden subcommand compiles a plugin for the plugin
/// engine and writes the `.cwasm`; it runs before GPUI and the crash hook.
#[test]
fn the_precompile_subcommand_compiles_a_component() {
    let wasm_path = repo_root().join("target/plugins/giphy.wasm");
    let bytes = match std::fs::read(&wasm_path) {
        Ok(bytes) => bytes,
        Err(_) => {
            eprintln!(
                "skipped: {} is missing; run `mise run client-plugins:build`",
                wasm_path.display()
            );
            return;
        }
    };
    assert_eq!(&bytes[0..4], b"\0asm", "giphy: a wasm binary");
    let mut exports = Vec::new();
    for payload in Parser::new(0).parse_all(&bytes) {
        if let Payload::ComponentExportSection(reader) = payload.unwrap() {
            for export in reader {
                let export = export.unwrap();
                exports.push((export.name.name.to_owned(), export.kind));
            }
        }
    }
    assert!(
        exports.iter().any(|(name, kind)| {
            *name == "parla:client-plugin/media-provider@0.2.0"
                && *kind == ComponentExternalKind::Instance
        }),
        "giphy: exports {exports:?}"
    );

    let dir = tempfile::tempdir().unwrap();
    let wasm = dir.path().join("giphy.wasm");
    std::fs::write(&wasm, &bytes).unwrap();
    let out = dir.path().join("giphy.cwasm");
    let output = Command::new(env!("CARGO_BIN_EXE_parla"))
        .arg(PRECOMPILE_SUBCOMMAND)
        .arg(&wasm)
        .arg(&out)
        .output()
        .expect("run the precompile subcommand");
    assert!(
        output.status.success(),
        "status {:?}: {}",
        output.status.code(),
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(out.is_file(), "the .cwasm was written");
    assert!(std::fs::metadata(&out).unwrap().len() > 0);
}

#[test]
fn the_precompile_subcommand_fails_on_a_bad_file() {
    let dir = tempfile::tempdir().unwrap();
    let wasm = dir.path().join("bad.wasm");
    std::fs::write(&wasm, b"not wasm").unwrap();
    let out = dir.path().join("bad.cwasm");
    let output = Command::new(env!("CARGO_BIN_EXE_parla"))
        .arg(PRECOMPILE_SUBCOMMAND)
        .arg(&wasm)
        .arg(&out)
        .output()
        .expect("run the precompile subcommand");
    assert_eq!(output.status.code(), Some(1));
    assert!(!output.stderr.is_empty(), "a message on stderr");
    assert!(!out.exists());
}

/// The catalog's icon exists and is a single-colour SVG using `currentColor`.
#[test]
fn each_plugin_has_a_current_colour_icon() {
    for id in ["giphy", "klipy"] {
        let path = repo_root().join("plugins/client").join(id).join("icon.svg");
        let svg = std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{e}"));
        assert!(svg.contains("currentColor"), "{id}: {}", path.display());
        let lower = svg.to_ascii_lowercase();
        assert!(!lower.contains("#"), "{id}: no fixed colours");
        assert!(!lower.contains("rgb("), "{id}: no fixed colours");
    }
}

/// Each official plugin shows its own glyph on its store card and in the
/// install dialog: GIF providers the GIF glyph, the GitHub plugin code.
#[test]
fn each_official_plugin_has_its_own_glyph() {
    use components::icon::IconName;
    assert_eq!(official::get("giphy").map(|o| o.glyph), Some(IconName::Gif));
    assert_eq!(official::get("klipy").map(|o| o.glyph), Some(IconName::Gif));
    assert_eq!(
        official::get("github").map(|o| o.glyph),
        Some(IconName::Code)
    );
    assert_eq!(
        official::get("linear").map(|o| o.glyph),
        Some(IconName::Link)
    );
    assert_eq!(
        official::get("notion").map(|o| o.glyph),
        Some(IconName::File)
    );
}

/// The official manifests name their authors and repository, so the store
/// card's byline and the install dialog's byline, repository chip and View
/// source have something to show.
#[test]
fn official_manifests_name_their_authors_and_repository() {
    for id in ["giphy", "klipy", "github", "linear", "notion"] {
        let m = plugin_manifest(id);
        assert_eq!(m.authors, ["Parla contributors"], "{id}");
        assert_eq!(
            m.repository.as_deref(),
            Some("https://github.com/oscarbc96/parla"),
            "{id}"
        );
    }
}

/// The install dialog for an official plugin: its glyph, the byline with
/// its authors, the repository chip and the full URL View source opens.
#[test]
fn the_install_dialog_names_the_official_plugin_source() {
    use components::icon::IconName;
    use i18n::{LocalePref, LocaleSet, Localizer};
    let chain = i18n::chain(
        &LocalePref::Code("en".parse().unwrap()),
        &[],
        LocaleSet::embedded(),
    );
    let l = Localizer::new(chain, &[components::catalog(), parla::catalog()]).unwrap();
    let consent = parla::plugins::consent::catalog_consent("giphy").expect("GIPHY");
    let info = parla::plugins::consent::install_info(&l, &consent);
    assert_eq!(info.glyph, IconName::Gif);
    assert_eq!(info.authors.as_deref(), Some("Parla contributors"));
    assert_eq!(
        info.repository.as_deref(),
        Some("github.com/oscarbc96/parla")
    );
    assert_eq!(
        info.source_url.as_deref(),
        Some("https://github.com/oscarbc96/parla")
    );
    assert!(info.official);

    let file = parla::plugins::consent::file_consent(
        "id = \"standup-notes\"\nname = \"Standup notes\"\nversion = \"0.3.1\"\n\
         api = \"0.2\"\nlicense = \"MIT\"\nactivation = [\"command:standup_notes::open\"]\n\n\
         [[commands]]\nid = \"open\"\ntitle = \"Open standup notes\"\n",
    )
    .expect("parses");
    let info = parla::plugins::consent::install_info(&l, &file);
    assert_eq!(info.glyph, IconName::Plug, "a file keeps the generic glyph");
    assert_eq!(info.source_url, None);
}

/// The Jira card names the packaged manifest's hosts and has no key or
/// local program.
#[test]
fn the_jira_card_matches_its_manifest() {
    let o = official::get("jira").expect("renderer plugin");
    assert_eq!(o.kind, official::OfficialKind::Renderer);
    assert!(o.key_url.is_none());
    assert_eq!(o.hosts, ["*.atlassian.net", "id.atlassian.com"]);
    let manifest = plugin_manifest("jira");
    assert!(manifest.capabilities.exec.is_empty());
    let hosts: Vec<&str> = manifest
        .capabilities
        .network
        .iter()
        .map(|host| host.as_str())
        .collect();
    assert_eq!(hosts, o.hosts);
    assert_eq!(manifest.contributions.renderers.len(), 1);
    assert_eq!(manifest.contributions.media_providers.len(), 0);
}

/// The Excalidraw card names the packaged manifest's hosts (the JSON store it
/// fetches from and the site its web view loads) and has no key or program.
#[test]
fn the_excalidraw_card_matches_its_manifest() {
    let o = official::get("excalidraw").expect("renderer plugin");
    assert_eq!(o.kind, official::OfficialKind::Renderer);
    assert!(o.key_url.is_none());
    assert_eq!(o.hosts, ["json.excalidraw.com", "excalidraw.com"]);
    let manifest = plugin_manifest("excalidraw");
    assert!(manifest.capabilities.exec.is_empty());
    let mut hosts: Vec<&str> = manifest
        .capabilities
        .network
        .iter()
        .map(|host| host.as_str())
        .collect();
    hosts.extend(manifest.capabilities.web.iter().map(|host| host.as_str()));
    assert_eq!(hosts, o.hosts);
    assert_eq!(manifest.contributions.renderers.len(), 1);
    assert_eq!(manifest.contributions.media_providers.len(), 0);
}
