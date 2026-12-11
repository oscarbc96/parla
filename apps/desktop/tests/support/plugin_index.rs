//! A plugin index signed with a key made for the test, served in front of a
//! test's own downloader. Never the real index key.

use std::io::Cursor;
use std::sync::Arc;

use futures::future::BoxFuture;
use parla::plugins::download::{DownloadError, Downloader};
use parla::plugins::index::{INDEX_FILE, SIG_FILE, index_url, trusted_comment};
use parla::plugins::official;
use sha2::{Digest, Sha256};

/// `index.json`, its signature and the public key that verifies it.
#[derive(Clone)]
pub struct SignedIndex {
    pub key: String,
    pub index: Vec<u8>,
    pub sig: Vec<u8>,
}

/// An index (sequence 1) listing each `(id, package)` at its catalog
/// manifest's version and plugin API.
pub fn signed_index(packages: &[(&str, &[u8])]) -> SignedIndex {
    let mut plugins = serde_json::Map::new();
    for (id, bytes) in packages {
        let m = official::manifest(id).unwrap_or_else(|| panic!("{id}: a catalog manifest"));
        let version = m.version.to_string();
        let sha: [u8; 32] = Sha256::digest(bytes).into();
        let hex: String = sha.iter().map(|b| format!("{b:02x}")).collect();
        plugins.insert(
            (*id).to_owned(),
            serde_json::json!([{
                "version": version,
                "tag": format!("client-plugin-{id}-v{version}"),
                "file": format!("{id}-{version}.parlaclientplugin"),
                "sha256": hex,
                "size": bytes.len(),
                "api": format!("{}.{}", m.api.0, m.api.1),
                "min_app": null,
                "manifest": official::manifest_source(id).unwrap_or_default(),
            }]),
        );
    }
    let index = serde_json::to_vec_pretty(&serde_json::json!({
        "schema": 1,
        "sequence": 1,
        "generated_at": "2026-12-04T00:00:00Z",
        "plugins": plugins,
        "blocked": [],
    }))
    .unwrap();
    let kp =
        minisign::KeyPair::generate_unencrypted_keypair(minisign::KeyAlgorithm::Ed25519).unwrap();
    let sig = minisign::sign(
        Some(&kp.pk),
        &kp.sk,
        Cursor::new(&index),
        Some(&trusted_comment(1)),
        None,
    )
    .unwrap()
    .into_string()
    .into_bytes();
    SignedIndex {
        key: kp.pk.to_base64(),
        index,
        sig,
    }
}

/// Answers the index URLs with `index` and everything else with `inner`.
pub struct WithIndex {
    pub index: SignedIndex,
    pub inner: Arc<dyn Downloader>,
}

impl WithIndex {
    pub fn new(index: SignedIndex, inner: Arc<dyn Downloader>) -> Arc<Self> {
        Arc::new(Self { index, inner })
    }
}

impl Downloader for WithIndex {
    fn fetch<'a>(&'a self, url: &'a str) -> BoxFuture<'a, Result<Vec<u8>, DownloadError>> {
        if url == index_url(INDEX_FILE) {
            let bytes = self.index.index.clone();
            return Box::pin(async move { Ok(bytes) });
        }
        if url == index_url(SIG_FILE) {
            let bytes = self.index.sig.clone();
            return Box::pin(async move { Ok(bytes) });
        }
        self.inner.fetch(url)
    }
}
