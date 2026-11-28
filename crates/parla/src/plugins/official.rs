//! The official GIF plugins the app knows about: their id, the name and
//! description the picker shows, the hosts they talk to, where the user gets a
//! key, and (from build time) the package file and its SHA-256.
//!
//! The app ships no plugin code. `crates/parla/build.rs` reads
//! `target/plugins/packages/index.json` (written by `mise run plugins:package`
//! from the same packages the release uploads) and embeds only this metadata.
//! Without it the catalog entry has no package and the app says the plugin is
//! not available in this build.

/// One official plugin's package, as built for this binary.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PackageMeta {
    pub version: &'static str,
    /// The `.parlaplugin` asset name of the release.
    pub file: &'static str,
    pub sha256: [u8; 32],
}

/// One official plugin. Copy: the table is static.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Official {
    pub id: &'static str,
    /// The service's own spelling (`GIPHY`, `KLIPY`).
    pub title: &'static str,
    /// The components catalog key of the one-line description.
    pub description_key: &'static str,
    /// The hosts the plugin's manifest grants, shown before it is installed.
    pub hosts: &'static [&'static str],
    /// Where the user creates an API key (https).
    pub key_url: &'static str,
    /// `None` when this build has no package (no index at build time).
    pub package: Option<PackageMeta>,
}

struct Definition {
    id: &'static str,
    title: &'static str,
    description_key: &'static str,
    hosts: &'static [&'static str],
    key_url: &'static str,
}

const DEFS: [Definition; 2] = [
    Definition {
        id: "giphy",
        title: "GIPHY",
        description_key: "gif-provider-giphy-description",
        hosts: &[
            "api.giphy.com",
            "media.giphy.com",
            "media0.giphy.com",
            "media1.giphy.com",
            "media2.giphy.com",
            "media3.giphy.com",
            "media4.giphy.com",
            "i.giphy.com",
        ],
        key_url: "https://developers.giphy.com/dashboard/",
    },
    Definition {
        id: "klipy",
        title: "KLIPY",
        description_key: "gif-provider-klipy-description",
        hosts: &[
            "api.klipy.com",
            "static.klipy.com",
            "static1.klipy.com",
            "static2.klipy.com",
        ],
        key_url: "https://partner.klipy.com/",
    },
];

include!(concat!(env!("OUT_DIR"), "/official_packages.rs"));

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
        package: package_for(def.id),
    }
}

/// Every official plugin, in the order the settings page lists them.
pub fn all() -> impl Iterator<Item = Official> {
    DEFS.iter().map(official)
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
        for o in all() {
            assert_eq!(get(o.id).map(|o| o.id), Some(o.id));
            assert!(o.key_url.starts_with("https://"));
            assert!(o.title == "GIPHY" || o.title == "KLIPY");
            assert!(!o.hosts.is_empty());
        }
        assert!(get("nope").is_none());
    }
}
