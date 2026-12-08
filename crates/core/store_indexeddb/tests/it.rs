// The browser store runs in a headless browser (`mise run web:test-browser`);
// on a host the crate is empty, so there is nothing to test.
#[cfg(all(target_arch = "wasm32", target_os = "unknown"))]
mod close;
#[cfg(all(target_arch = "wasm32", target_os = "unknown"))]
mod connections;
#[cfg(all(target_arch = "wasm32", target_os = "unknown"))]
mod contract;
#[cfg(all(target_arch = "wasm32", target_os = "unknown"))]
mod eager;
#[cfg(all(target_arch = "wasm32", target_os = "unknown"))]
mod rules;
#[cfg(all(target_arch = "wasm32", target_os = "unknown"))]
mod schema;
#[cfg(all(target_arch = "wasm32", target_os = "unknown"))]
mod search_index;
#[cfg(all(target_arch = "wasm32", target_os = "unknown"))]
mod support;

#[cfg(all(target_arch = "wasm32", target_os = "unknown"))]
wasm_bindgen_test::wasm_bindgen_test_configure!(run_in_browser);
