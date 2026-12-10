//! Embeds `macos/Info.plist` (microphone and camera usage strings) into the
//! `parla` binary on macOS, so a plain `cargo run` build carries the text the
//! system shows in its media prompts and the call helper (this same binary)
//! is attributed to Parla. The bundle build ships the same file.
//!
//! On Windows, compiles `windows/parla.rc` (the app icon and the version
//! resource) into `parla.exe`.
//!
//! Also records the build the About window shows: the commit, its date and
//! the target triple (`PARLA_BUILD_COMMIT`, `PARLA_BUILD_DATE`,
//! `PARLA_BUILD_TARGET`).

use std::path::Path;
use std::process::Command;

fn main() {
    println!("cargo:rerun-if-changed=macos/Info.plist");
    let dir = std::env::var("CARGO_MANIFEST_DIR").expect("manifest dir");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("macos") {
        println!(
            "cargo:rustc-link-arg-bin=parla=-Wl,-sectcreate,__TEXT,__info_plist,{dir}/macos/Info.plist"
        );
    }
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        embed_windows_resources();
    }
    build_info(Path::new(&dir));
}

/// The icon and version resource of `parla.exe` (`windows/parla.rc`). The
/// version resource wants four numbers; a pre-release suffix is dropped.
fn embed_windows_resources() {
    println!("cargo:rerun-if-changed=windows/parla.rc");
    println!("cargo:rerun-if-changed=windows/parla.manifest.xml");
    println!("cargo:rerun-if-changed=../../assets/icons/app/icon.ico");
    let version = std::env::var("CARGO_PKG_VERSION").expect("package version");
    let number = |key: &str| {
        std::env::var(key)
            .ok()
            .and_then(|v| v.parse::<u16>().ok())
            .unwrap_or(0)
    };
    let comma = format!(
        "PARLA_VERSION_COMMA={},{},{},0",
        number("CARGO_PKG_VERSION_MAJOR"),
        number("CARGO_PKG_VERSION_MINOR"),
        number("CARGO_PKG_VERSION_PATCH")
    );
    let quoted = format!("PARLA_VERSION=\"{version}\"");
    if let Err(e) = embed_resource::compile_for("windows/parla.rc", ["parla"], [comma, quoted])
        .manifest_optional()
    {
        println!("cargo:warning=windows resources not embedded: {e}");
    }
}

/// The About window's Build row. A packaging job may pass the commit in
/// `PARLA_BUILD_COMMIT`; outside a git checkout (a source tarball) the commit
/// and date are empty and the row shows the target alone.
fn build_info(dir: &Path) {
    let git = |args: &[&str]| -> Option<String> {
        let out = Command::new("git")
            .args(args)
            .current_dir(dir)
            .output()
            .ok()?;
        if !out.status.success() {
            return None;
        }
        let text = String::from_utf8(out.stdout).ok()?.trim().to_string();
        (!text.is_empty()).then_some(text)
    };
    println!("cargo:rerun-if-env-changed=PARLA_BUILD_COMMIT");
    // The update public key is read with `option_env!` (updates/package.rs).
    println!("cargo:rerun-if-env-changed=PARLA_UPDATE_PUBLIC_KEY");
    let commit = std::env::var("PARLA_BUILD_COMMIT")
        .ok()
        .filter(|c| !c.is_empty())
        .or_else(|| git(&["rev-parse", "--short=7", "HEAD"]))
        .unwrap_or_default();
    let date = git(&["log", "-1", "--format=%cs"]).unwrap_or_default();
    let target = std::env::var("TARGET").unwrap_or_default();
    println!("cargo:rustc-env=PARLA_BUILD_COMMIT={commit}");
    println!("cargo:rustc-env=PARLA_BUILD_DATE={date}");
    println!("cargo:rustc-env=PARLA_BUILD_TARGET={target}");
    // Run again when HEAD moves: HEAD itself (a checkout), its reflog (every
    // commit) and the branch it names. Only existing files, or Cargo would
    // rerun the script on every build.
    let watch = |path: Option<String>| {
        if let Some(p) = path.map(|p| dir.join(p)).filter(|p| p.exists()) {
            println!("cargo:rerun-if-changed={}", p.display());
        }
    };
    watch(git(&["rev-parse", "--git-path", "HEAD"]));
    watch(git(&["rev-parse", "--git-path", "logs/HEAD"]));
    if let Some(branch) = git(&["symbolic-ref", "-q", "HEAD"]) {
        watch(git(&["rev-parse", "--git-path", branch.as_str()]));
    }
}
