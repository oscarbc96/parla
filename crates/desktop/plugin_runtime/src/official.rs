//! The official plugins the app knows about: their id and the name and
//! description the UI shows.
//!
//! The app ships no plugin code and no package list: which package to
//! install comes from the signed plugin index ([`super::index`]), which the
//! manager fetches at run time ([`super::manager::PluginManager::package`]).
//! A build without the index key has no package and says the plugin is not
//! available. The catalog embeds each plugin's `plugin.toml`, so the
//! Settings page can describe permissions and settings before a package has
//! been installed. An installed package's manifest wins.

use std::sync::{Arc, OnceLock};

use client_plugin_host::manifest::{Manifest, ManifestSource, parse};
use components::icon::IconName;

/// The package to install for one official plugin: the signed index's
/// selected entry, or a row of the local packer index in a debug build.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PackageMeta {
    pub version: semver::Version,
    /// The `.parlaclientplugin` asset name.
    pub file: String,
    pub sha256: [u8; 32],
    /// Where it is downloaded from (empty for a local package).
    pub url: String,
    /// The plugin API the index lists (`None` for a local package).
    pub api: Option<(u16, u16)>,
    /// The user's pin, when it no longer resolves to a runnable version and
    /// this package is the channel's pick instead.
    pub dropped_pin: Option<String>,
    /// The package's `plugin.toml` as the signed index carries it (`None`
    /// for a local package), so a caller can compare its permissions with
    /// the grant without downloading the package.
    pub manifest: Option<String>,
}

/// What the plugin contributes; the settings page shows a different card for
/// each kind.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OfficialKind {
    /// A GIF search provider with an API key (`gifs.providers`).
    Media,
    /// A renderer whose previews appear under messages.
    Renderer,
}

/// One official plugin. Copy: the table is static.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Official {
    pub id: &'static str,
    /// The service's own spelling (`GIPHY`, `KLIPY`).
    pub title: &'static str,
    /// The components catalog key of the one-line description, for GIF
    /// providers. Empty for plugins with their own settings card.
    pub description_key: &'static str,
    /// The hosts the plugin's manifest grants, shown before it is installed.
    pub hosts: &'static [&'static str],
    /// Where the user creates an API key (https). No key for other plugins.
    pub key_url: Option<&'static str>,
    pub kind: OfficialKind,
    /// Its own glyph: the store card's and the install dialog's tile.
    pub glyph: IconName,
}

const GIPHY_HOSTS: &[&str] = &[
    "api.giphy.com",
    "media.giphy.com",
    "media0.giphy.com",
    "media1.giphy.com",
    "media2.giphy.com",
    "media3.giphy.com",
    "media4.giphy.com",
    "i.giphy.com",
];
const KLIPY_HOSTS: &[&str] = &[
    "api.klipy.com",
    "static.klipy.com",
    "static1.klipy.com",
    "static2.klipy.com",
];

struct Definition {
    id: &'static str,
    title: &'static str,
    description_key: &'static str,
    hosts: &'static [&'static str],
    key_url: Option<&'static str>,
    kind: OfficialKind,
    glyph: IconName,
}

const DEFS: [Definition; 7] = [
    Definition {
        id: "giphy",
        title: "GIPHY",
        description_key: "picker-description",
        hosts: GIPHY_HOSTS,
        key_url: Some("https://developers.giphy.com/dashboard/"),
        kind: OfficialKind::Media,
        glyph: IconName::Gif,
    },
    Definition {
        id: "klipy",
        title: "KLIPY",
        description_key: "picker-description",
        hosts: KLIPY_HOSTS,
        key_url: Some("https://partner.klipy.com/"),
        kind: OfficialKind::Media,
        glyph: IconName::Gif,
    },
    Definition {
        id: "github",
        title: "GitHub",
        description_key: "",
        hosts: &["api.github.com", "github.com", "raw.githubusercontent.com"],
        key_url: None,
        kind: OfficialKind::Renderer,
        glyph: IconName::Code,
    },
    Definition {
        id: "linear",
        title: "Linear",
        description_key: "",
        hosts: &["api.linear.app", "linear.app"],
        key_url: None,
        kind: OfficialKind::Renderer,
        glyph: IconName::Link,
    },
    Definition {
        id: "jira",
        title: "Jira",
        description_key: "",
        hosts: &["*.atlassian.net", "id.atlassian.com"],
        key_url: None,
        kind: OfficialKind::Renderer,
        glyph: IconName::Code,
    },
    Definition {
        id: "excalidraw",
        title: "Excalidraw",
        description_key: "",
        hosts: &["json.excalidraw.com", "excalidraw.com"],
        key_url: None,
        kind: OfficialKind::Renderer,
        glyph: IconName::Pencil,
    },
    Definition {
        id: "notion",
        title: "Notion",
        description_key: "",
        hosts: &["api.notion.com", "www.notion.so"],
        key_url: None,
        kind: OfficialKind::Renderer,
        glyph: IconName::File,
    },
];

include!(concat!(env!("OUT_DIR"), "/official_manifests.rs"));

/// The catalog copy of `id`'s manifest, parsed once. Only metadata: no wasm,
/// no instance. An installed package's manifest takes precedence in the UI.
pub fn manifest(id: &str) -> Option<Arc<Manifest>> {
    static PARSED: OnceLock<Vec<(&'static str, Arc<Manifest>)>> = OnceLock::new();
    let all = PARSED.get_or_init(|| {
        OFFICIAL_MANIFESTS
            .iter()
            .filter_map(|(id, toml)| {
                parse(toml, ManifestSource::Package)
                    .ok()
                    .map(|m| (*id, Arc::new(m)))
            })
            .collect()
    });
    all.iter()
        .find(|(candidate, _)| *candidate == id)
        .map(|(_, m)| m.clone())
}

/// The catalog copy of `id`'s `plugin.toml`, verbatim.
pub fn manifest_source(id: &str) -> Option<&'static str> {
    OFFICIAL_MANIFESTS
        .iter()
        .find(|(candidate, _)| *candidate == id)
        .map(|(_, toml)| *toml)
}

fn official(def: &Definition) -> Official {
    Official {
        id: def.id,
        title: def.title,
        description_key: def.description_key,
        hosts: def.hosts,
        key_url: def.key_url,
        kind: def.kind,
        glyph: def.glyph,
    }
}

/// Every official plugin, in the order the settings page lists them.
pub fn all() -> impl Iterator<Item = Official> {
    DEFS.iter().map(official)
}

/// The official GIF providers, in `all()` order.
pub fn media() -> impl Iterator<Item = Official> {
    DEFS.iter()
        .filter(|d| d.kind == OfficialKind::Media)
        .map(official)
}

/// The official plugin named `id`, if it is one.
pub fn get(id: &str) -> Option<Official> {
    DEFS.iter().find(|d| d.id == id).map(official)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_table_names_one_provider_each() {
        for o in media() {
            assert_eq!(get(o.id).map(|o| o.id), Some(o.id));
            assert!(o.key_url.is_some_and(|url| url.starts_with("https://")));
            assert!(o.title == "GIPHY" || o.title == "KLIPY");
            assert!(!o.hosts.is_empty());
        }
        let gh = get("github").expect("renderer plugin");
        assert_eq!(gh.kind, OfficialKind::Renderer);
        assert_eq!(gh.key_url, None);
        assert!(gh.hosts.contains(&"api.github.com"));
        let gh_manifest = manifest("github").expect("the catalog's manifest");
        assert_eq!(gh_manifest.id.as_str(), "github");
        assert!(gh_manifest.capabilities.exec.is_empty());
        assert!(
            gh_manifest
                .capabilities
                .network
                .iter()
                .any(|host| host.as_str() == "api.github.com")
        );
        assert_eq!(gh_manifest.settings.len(), 3);
        let jira = get("jira").expect("renderer plugin");
        assert_eq!(jira.kind, OfficialKind::Renderer);
        assert_eq!(jira.hosts, ["*.atlassian.net", "id.atlassian.com"]);
        let jira_manifest = manifest("jira").expect("the catalog's manifest");
        assert_eq!(jira_manifest.id.as_str(), "jira");
        assert!(jira_manifest.capabilities.exec.is_empty());
        assert!(
            jira_manifest
                .capabilities
                .network
                .iter()
                .any(|host| host.as_str() == "*.atlassian.net")
        );
        let board = get("excalidraw").expect("renderer plugin");
        assert_eq!(board.kind, OfficialKind::Renderer);
        assert_eq!(board.hosts, ["json.excalidraw.com", "excalidraw.com"]);
        let board_manifest = manifest("excalidraw").expect("the catalog's manifest");
        assert_eq!(board_manifest.id.as_str(), "excalidraw");
        assert!(board_manifest.capabilities.exec.is_empty());
        assert!(
            board_manifest
                .capabilities
                .network
                .iter()
                .any(|host| host.as_str() == "json.excalidraw.com")
        );
        assert!(
            board_manifest
                .capabilities
                .web
                .iter()
                .any(|host| host.as_str() == "excalidraw.com")
        );
        assert!(get("nope").is_none());
    }
}
