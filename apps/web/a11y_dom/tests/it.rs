//! The one integration test binary of `a11y_dom`; add new test files here.
//! The host tests run natively; `browser` runs in headless Chrome
//! (`mise run web:test-browser`).

#[cfg(not(target_arch = "wasm32"))]
mod aria;
#[cfg(target_arch = "wasm32")]
mod browser;
#[cfg(not(target_arch = "wasm32"))]
mod focus;
#[cfg(not(target_arch = "wasm32"))]
mod ops;
#[cfg(not(target_arch = "wasm32"))]
mod property;
#[cfg(not(target_arch = "wasm32"))]
mod roles;
#[cfg(not(target_arch = "wasm32"))]
mod support;
