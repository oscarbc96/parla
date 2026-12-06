//! With the `guest-page` feature, lists the built join page
//! (`apps/server/guest-page/dist`, or `PARLA_GUEST_PAGE_DIST`) for
//! `guest_page::GuestPage::embedded` to include. With the `web-client`
//! feature, lists the built browser client (`apps/web/dist`, or
//! `PARLA_WEB_DIST`; a placeholder page when it is not built) for
//! `web_client::WebClient::embedded`. Without them, nothing.

use std::path::{Path, PathBuf};

const PLACEHOLDER: &str = "<!doctype html><html lang=\"en\"><meta charset=\"utf-8\"><title>Parla</title><p>The Parla web client is not built into this server.</p></html>";

fn main() {
    println!("cargo::rerun-if-changed=build.rs");
    if std::env::var_os("CARGO_FEATURE_WEB_CLIENT").is_some() {
        web_client();
    }
    if std::env::var_os("CARGO_FEATURE_GUEST_PAGE").is_some() {
        guest_page();
    }
}

/// Lists `apps/web/dist` (`index.html`, `assets/*`, `version.txt`), or a
/// placeholder index while the client is not built.
fn web_client() {
    println!("cargo::rerun-if-env-changed=PARLA_WEB_DIST");
    let manifest = PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").expect("manifest dir"));
    let out = PathBuf::from(std::env::var("OUT_DIR").expect("out dir"));
    let wanted = std::env::var_os("PARLA_WEB_DIST")
        .map(PathBuf::from)
        .unwrap_or_else(|| manifest.join("../web/dist"));
    // A directory that does not exist yet is watched through its parent.
    println!(
        "cargo::rerun-if-changed={}",
        if wanted.exists() {
            wanted.display().to_string()
        } else {
            manifest.join("..").display().to_string()
        }
    );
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
                files.push((format!("assets/{name}"), e.path()));
            }
        }
        _ => {
            let p = out.join("web_client_placeholder.html");
            std::fs::write(&p, PLACEHOLDER).expect("write the placeholder");
            files.push(("index.html".to_owned(), p));
        }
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

fn guest_page() {
    println!("cargo::rerun-if-env-changed=PARLA_GUEST_PAGE_DIST");
    let manifest = PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").expect("manifest dir"));
    let dist = std::env::var_os("PARLA_GUEST_PAGE_DIST")
        .map(PathBuf::from)
        .unwrap_or_else(|| manifest.join("guest-page/dist"));
    let dist = dist.canonicalize().unwrap_or_else(|_| {
        panic!(
            "the guest-page feature needs the built join page in {}: run `mise run server:guest-page` first",
            dist.display()
        )
    });
    println!("cargo::rerun-if-changed={}", dist.display());
    let mut files = vec![];
    let index = dist.join("index.html");
    assert!(index.is_file(), "{} is missing", index.display());
    files.push(("index.html".to_owned(), index));
    for dir in ["assets", "root"] {
        let d = dist.join(dir);
        println!("cargo::rerun-if-changed={}", d.display());
        let mut names: Vec<_> = std::fs::read_dir(&d)
            .unwrap_or_else(|e| panic!("{}: {e}", d.display()))
            .filter_map(|e| e.ok())
            .filter(|e| e.path().is_file())
            .collect();
        names.sort_by_key(|e| e.file_name());
        for e in names {
            let name = e.file_name().to_string_lossy().into_owned();
            files.push((format!("{dir}/{name}"), e.path()));
        }
    }
    let mut out = String::from("pub static FILES: &[(&str, &[u8])] = &[\n");
    for (name, path) in &files {
        println!("cargo::rerun-if-changed={}", path.display());
        out.push_str(&format!(
            "    ({name:?}, include_bytes!({:?})),\n",
            path.display().to_string()
        ));
    }
    out.push_str("];\n");
    let dest = Path::new(&std::env::var("OUT_DIR").expect("out dir")).join("guest_page_files.rs");
    std::fs::write(dest, out).expect("write the guest page list");
}
