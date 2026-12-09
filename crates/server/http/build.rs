//! With the `web-client` feature, lists the built browser client
//! (`apps/web/dist`, or `PARLA_WEB_DIST`, call module included) for
//! `web_client::WebClient::embedded`; without a real `index.html` there it
//! lists nothing and warns, and the server serves no client and no guest call
//! page; a release build (`PARLA_RELEASE_BUILD` set, as
//! `mise-tasks/server/release` does) fails instead, so a released server never
//! ships without the app (or without its call module). Without the feature, nothing.
//!
//! The deprecated `guest-page` feature (an alias of `web-client`) fails
//! instead of warning: with `PARLA_GUEST_PAGE_DIST` set, or when the build has
//! no call module (`call/index.html`), so an old command line never builds
//! green into a server whose `/call/<code>` answers 404.

use std::path::{Path, PathBuf};

#[path = "src/web_client_names.rs"]
mod web_client_names;

/// Mirrors `guest_page::ROOT_FILES` (a build script cannot use the crate).
const ROOT_FILES: [&str; 2] = ["mic_encoder_worklet.js", "mic_encoder_bg.wasm"];

fn main() {
    println!("cargo::rerun-if-changed=build.rs");
    println!("cargo::rerun-if-env-changed=PARLA_GUEST_PAGE_DIST");
    let alias = std::env::var_os("CARGO_FEATURE_GUEST_PAGE").is_some();
    if std::env::var_os("PARLA_GUEST_PAGE_DIST").is_some() {
        if alias {
            panic!(
                "PARLA_GUEST_PAGE_DIST is gone with the guest-page feature: the guest call page is the call module of the browser app build. Build it with `mise run web:build` (apps/web/dist, or PARLA_WEB_DIST) and build the server with `--features web-client`"
            );
        }
        println!(
            "cargo::warning=PARLA_GUEST_PAGE_DIST is ignored: the guest call page is the call module of the browser app build (`mise run web:build`, apps/web/dist or PARLA_WEB_DIST)"
        );
    }
    if std::env::var_os("CARGO_FEATURE_WEB_CLIENT").is_some() {
        web_client(alias);
    }
}

/// Lists `apps/web/dist` (`index.html`, `assets/*`, `version.txt`, and the
/// call module under `call/`), or
/// nothing while the client is not built. An asset the server would refuse
/// at startup (`WebClient::from_files`) fails the build instead.
fn web_client(guest_alias: bool) {
    println!("cargo::rerun-if-env-changed=PARLA_WEB_DIST");
    println!("cargo::rerun-if-env-changed=PARLA_RELEASE_BUILD");
    let manifest = PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").expect("manifest dir"));
    let out = PathBuf::from(std::env::var("OUT_DIR").expect("out dir"));
    let wanted = std::env::var_os("PARLA_WEB_DIST")
        .map(PathBuf::from)
        .unwrap_or_else(|| manifest.join("../../../apps/web/dist"));
    // A directory that does not exist yet is watched through its nearest
    // existing parent (not all of `apps/`).
    let watched = wanted
        .ancestors()
        .find(|p| p.exists())
        .unwrap_or(&manifest)
        .to_path_buf();
    println!("cargo::rerun-if-changed={}", watched.display());
    let mut files: Vec<(String, PathBuf)> = vec![];
    match wanted.canonicalize() {
        Ok(dist) if dist.join("index.html").is_file() => {
            files.push(("index.html".to_owned(), dist.join("index.html")));
            if dist.join("version.txt").is_file() {
                files.push(("version.txt".to_owned(), dist.join("version.txt")));
            }
            let d = dist.join("assets");
            println!("cargo::rerun-if-changed={}", d.display());
            let mut names: Vec<_> = std::fs::read_dir(&d)
                .into_iter()
                .flatten()
                .filter_map(|e| e.ok())
                .filter(|e| e.path().is_file())
                .collect();
            names.sort_by_key(|e| e.file_name());
            for e in names {
                let name = e.file_name().to_string_lossy().into_owned();
                assert!(
                    web_client_names::plain_name(&name),
                    "assets/{name}: not a plain file name"
                );
                assert!(
                    web_client_names::content_type(&name).is_some(),
                    "assets/{name}: unknown file type"
                );
                files.push((format!("assets/{name}"), e.path()));
            }
            let has_call = call_module(&dist, &mut files);
            assert!(
                has_call || !guest_alias,
                "the guest-page feature needs the call module of the browser app build, and {} has no call/index.html: run `mise run web:build` and build with `--features web-client`",
                dist.display()
            );
            if !has_call {
                let release =
                    std::env::var_os("PARLA_RELEASE_BUILD").is_some_and(|v| !v.is_empty());
                let msg = format!(
                    "{} has no call/index.html: this server will not serve guest call links (/call/<code>); run `mise run web:build`",
                    dist.display()
                );
                if release {
                    panic!(
                        "a release build needs the call module of the browser app build, and {msg}"
                    );
                }
                println!("cargo::warning=the web-client feature found a built client in {msg}");
            }
        }
        _ if guest_alias => panic!(
            "the guest-page feature needs the call module of the browser app build, and {} has no built client (index.html is missing): run `mise run web:build` and build with `--features web-client`",
            wanted.display()
        ),
        _ if std::env::var_os("PARLA_RELEASE_BUILD").is_some_and(|v| !v.is_empty()) => panic!(
            "a release build needs the built browser client in {} (index.html is missing): run `mise run web:build` first",
            wanted.display()
        ),
        _ => println!(
            "cargo::warning=the web-client feature found no built client in {} (index.html is missing): this server will not serve one, nor guest call links (/call/<code>)",
            wanted.display()
        ),
    }
    let mut list = String::from("pub static FILES: &[(&str, &[u8])] = &[\n");
    for (name, path) in &files {
        println!("cargo::rerun-if-changed={}", path.display());
        list.push_str(&format!(
            "    ({name:?}, include_bytes!({:?})),\n",
            path.display().to_string()
        ));
    }
    list.push_str("];\n");
    std::fs::write(out.join("web_client_files.rs"), list).expect("write the client list");
}

/// Adds the call module of the bundle (`call/index.html`, `call/assets/*`,
/// `call/root/*`), when `mise run web:build` made one. Only the types the join
/// page serves (js, wasm, css) and plain names pass; anything else fails the
/// build, as `GuestPage::from_files` would fail the server. Returns whether
/// the bundle had a call module.
fn call_module(dist: &Path, files: &mut Vec<(String, PathBuf)>) -> bool {
    let call = dist.join("call");
    if !call.join("index.html").is_file() {
        return false;
    }
    println!("cargo::rerun-if-changed={}", call.display());
    files.push(("call/index.html".to_owned(), call.join("index.html")));
    for dir in ["assets", "root"] {
        let d = call.join(dir);
        println!("cargo::rerun-if-changed={}", d.display());
        let mut names: Vec<_> = std::fs::read_dir(&d)
            .unwrap_or_else(|e| panic!("{}: {e} (a partial call module)", d.display()))
            .filter_map(|e| e.ok())
            .filter(|e| e.path().is_file())
            .collect();
        assert!(
            !names.is_empty(),
            "{} has no files (a partial call module)",
            d.display()
        );
        names.sort_by_key(|e| e.file_name());
        for e in names {
            let name = e.file_name().to_string_lossy().into_owned();
            assert!(
                web_client_names::plain_name(&name),
                "call/{dir}/{name}: not a plain file name"
            );
            // The two files the upstream library fetches from the site root
            // (`guest_page::ROOT_FILES`); the server refuses any other.
            assert!(
                dir != "root" || ROOT_FILES.contains(&name.as_str()),
                "call/root/{name}: not one of {ROOT_FILES:?}"
            );
            assert!(
                matches!(
                    name.rsplit_once('.').map(|x| x.1),
                    Some("js" | "wasm" | "css")
                ),
                "call/{dir}/{name}: unknown file type"
            );
            files.push((format!("call/{dir}/{name}"), e.path()));
        }
    }
    true
}
