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
        assert!(
            o.description_key.starts_with("gif-provider-"),
            "{id}: {}",
            o.description_key
        );
    }
    assert!(official::get("nope").is_none());
}

/// The renderer's catalog card describes the packaged manifest: its exec
/// shapes and URL patterns, but no API key or network host.
#[test]
fn the_github_card_matches_its_manifest() {
    let o = official::get("github").expect("renderer plugin");
    assert_eq!(o.kind, official::OfficialKind::Renderer);
    assert!(o.key_url.is_none());
    assert!(o.hosts.is_empty());
    let manifest = plugin_manifest("github");
    assert!(manifest.capabilities.network.is_empty());
    assert_eq!(manifest.contributions.media_providers.len(), 0);
    assert_eq!(manifest.contributions.renderers.len(), 1);

    let shapes: Vec<String> = manifest
        .capabilities
        .exec
        .iter()
        .flat_map(|rule| {
            assert_eq!(rule.program, "gh");
            rule.allow.iter().map(|shape| {
                let shape = shape
                    .0
                    .iter()
                    .map(|part| part.as_str())
                    .collect::<Vec<_>>()
                    .join(" ");
                format!("{} {}", rule.program, shape)
            })
        })
        .collect();
    let catalog_manifest = official::manifest("github").expect("catalog manifest");
    assert_eq!(shapes, github_exec_lines(&catalog_manifest));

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

/// The build embeds only the metadata of `target/plugins/packages/index.json`.
#[test]
fn embedded_packages_match_the_packages_index() {
    let index = repo_root().join("target/plugins/packages/index.json");
    let text = match std::fs::read_to_string(&index) {
        Ok(text) => text,
        Err(_) => {
            eprintln!(
                "skipped: {} is missing; run `mise run client-plugins:package`",
                index.display()
            );
            for o in official::all() {
                assert_eq!(o.package, None, "{} has no index at build time", o.id);
            }
            return;
        }
    };
    let entries: Vec<serde_json::Value> = serde_json::from_str(&text).unwrap();
    for o in official::all() {
        let Some(package) = o.package else {
            eprintln!(
                "skipped: {} had no package at build time; rebuild after `mise run client-plugins:package`",
                o.id
            );
            continue;
        };
        let entry = entries
            .iter()
            .find(|e| e["id"] == o.id)
            .unwrap_or_else(|| panic!("{}: in the index", o.id));
        assert_eq!(entry["version"], package.version, "{}", o.id);
        assert_eq!(entry["file"], package.file, "{}", o.id);
        let sha: String = entry["sha256"].as_str().unwrap().to_owned();
        let hex: String = package.sha256.iter().map(|b| format!("{b:02x}")).collect();
        assert_eq!(sha, hex, "{}", o.id);
        let version = plugin_manifest(o.id).version.to_string();
        assert_eq!(package.version, version, "{}", o.id);
        assert_eq!(
            package.file,
            format!("{}-{version}.parlaclientplugin", o.id),
            "{}",
            o.id
        );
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
            *name == "parla:client-plugin/media-provider@0.1.0"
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
}

/// The official manifests name their authors and repository, so the store
/// card's byline and the install dialog's byline, repository chip and View
/// source have something to show.
#[test]
fn official_manifests_name_their_authors_and_repository() {
    for id in ["giphy", "klipy", "github"] {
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
         api = \"0.1\"\nlicense = \"MIT\"\nactivation = [\"command:standup_notes::open\"]\n\n\
         [[commands]]\nid = \"open\"\ntitle = \"Open standup notes\"\n",
    )
    .expect("parses");
    let info = parla::plugins::consent::install_info(&l, &file);
    assert_eq!(info.glyph, IconName::Plug, "a file keeps the generic glyph");
    assert_eq!(info.source_url, None);
}
