//! The official plugins the app knows about: their id, the name and
//! description the UI shows, and (from build time) the package file and its
//! SHA-256.
//!
//! The app ships no plugin code. `crates/parla/build.rs` reads
//! `target/plugins/packages/index.json` (written by `mise run plugins:package`
//! from the same packages the release uploads) and embeds only this metadata.
//! Without it the catalog entry has no package and the app says the plugin is
//! not available in this build. The catalog also embeds each plugin's
//! `plugin.toml`, so the Settings page can describe permissions and settings
//! before a package has been installed. An installed package's manifest wins.

use std::sync::{Arc, OnceLock};

use components::icon::IconName;
use plugin_host::manifest::{Manifest, ManifestSource, parse};

/// One official plugin's package, as built for this binary.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PackageMeta {
    pub version: &'static str,
    /// The `.parlaplugin` asset name of the release.
    pub file: &'static str,
    pub sha256: [u8; 32],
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
    /// `None` when this build has no package (no index at build time).
    pub package: Option<PackageMeta>,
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

const DEFS: [Definition; 3] = [
    Definition {
        id: "giphy",
        title: "GIPHY",
        description_key: "gif-provider-giphy-description",
        hosts: GIPHY_HOSTS,
        key_url: Some("https://developers.giphy.com/dashboard/"),
        kind: OfficialKind::Media,
        glyph: IconName::Gif,
    },
    Definition {
        id: "klipy",
        title: "KLIPY",
        description_key: "gif-provider-klipy-description",
        hosts: KLIPY_HOSTS,
        key_url: Some("https://partner.klipy.com/"),
        kind: OfficialKind::Media,
        glyph: IconName::Gif,
    },
    Definition {
        id: "github-previewer",
        title: "GitHub previewer",
        description_key: "",
        hosts: &[], // no network grant: every read goes through the local gh
        key_url: None,
        kind: OfficialKind::Renderer,
        glyph: IconName::Code,
    },
];

include!(concat!(env!("OUT_DIR"), "/official_packages.rs"));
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

fn package_for(id: &str) -> Option<PackageMeta> {
    BUILD_PACKAGES
        .iter()
        .find(|(package_id, ..)| *package_id == id)
        .map(|(_, version, file, sha256)| PackageMeta {
            version,
            file,
            sha256: *sha256,
        })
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
        package: package_for(def.id),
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
        let gh = get("github-previewer").expect("renderer plugin");
        assert_eq!(gh.kind, OfficialKind::Renderer);
        assert_eq!(gh.key_url, None);
        assert!(gh.hosts.is_empty());
        let manifest = manifest("github-previewer").expect("the catalog's manifest");
        assert_eq!(manifest.id.as_str(), "github-previewer");
        assert_eq!(manifest.capabilities.exec.len(), 1);
        assert_eq!(manifest.settings.len(), 3);
        assert!(get("nope").is_none());
    }
}
