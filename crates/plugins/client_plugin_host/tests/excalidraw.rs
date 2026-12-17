//! The built Excalidraw plugin under the host engine: a shared drawing whose
//! scene JSON is at the 512 KiB cap renders inside the manifest's memory limit
//! (a trap here would count toward quarantine).

use crate::common;

use client_plugin_host::caps::Grant;
use client_plugin_host::engine::PluginEngine;
use client_plugin_host::manifest::{ManifestSource, parse};
use client_plugin_host::renderer::render;
use client_plugin_host::view::InvokeContext;

const KEY: &str = "AAECAwQFBgcICQoLDA0ODw";

fn plugin_dir() -> std::path::PathBuf {
    std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../../plugins/client/excalidraw")
}

#[test]
fn a_drawing_at_the_json_cap_renders_within_the_memory_limit() {
    let wasm = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../../target/plugins/excalidraw.wasm");
    if !wasm.is_file() {
        eprintln!(
            "skipped: {} is missing; run `mise run client-plugins:build`",
            wasm.display()
        );
        return;
    }
    let manifest_toml = std::fs::read_to_string(plugin_dir().join("plugin.toml")).unwrap();
    let manifest = std::sync::Arc::new(parse(&manifest_toml, ManifestSource::Package).unwrap());
    assert_eq!(manifest.limits.memory_mb, 32);
    let payload = std::fs::read(plugin_dir().join("tests/fixtures/at-cap.bin")).unwrap();
    common::runtime().block_on(async {
        // The test profile runs the Pulley interpreter unoptimised, many times
        // slower than the app: stretch the deadline, the memory limit is what
        // this checks. CI runners took 46 s on Linux, past an 8x (40 s) deadline.
        let engine = PluginEngine::new().with_deadline_scale(40);
        let backend = common::memory_backend();
        backend.script(200, vec![], payload);
        let grant = Grant::from_manifest(&manifest);
        let mut plugin = common::instantiate(
            &engine,
            &wasm,
            common::context(manifest.clone(), grant, backend.clone()),
        )
        .await;
        let ctx = InvokeContext {
            workspace: None,
            conversation: None,
            thread: None,
            message: None,
        };
        let url = format!("https://excalidraw.com/#json=abc123,{KEY}");
        let rendered = render(&engine, &mut plugin, "view-1", "excalidraw", &url, &ctx)
            .await
            .unwrap_or_else(|e| panic!("render trapped or failed: {e:?}"));
        assert_eq!(backend.requests().len(), 1);
        // The thumbnail made it into the card.
        assert!(
            format!("{:?}", rendered.tree).contains("thumb"),
            "no thumbnail in {:?}",
            rendered.tree
        );
    });
}
