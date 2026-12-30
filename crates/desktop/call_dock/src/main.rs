//! `Parla Call.app`: the Dock icon of a running call. See the library.

#[cfg(target_os = "macos")]
mod macos;

#[cfg(target_os = "macos")]
fn main() {
    macos::run();
}

/// Only macOS has a Dock; the crate still builds with the workspace.
#[cfg(not(target_os = "macos"))]
fn main() {}
