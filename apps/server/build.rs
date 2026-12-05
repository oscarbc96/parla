//! With the `guest-page` feature, lists the built join page
//! (`apps/server/guest-page/dist`, or `PARLA_GUEST_PAGE_DIST`) for
//! `guest_page::GuestPage::embedded` to include. Without it, nothing.

use std::path::{Path, PathBuf};

fn main() {
    println!("cargo::rerun-if-changed=build.rs");
    if std::env::var_os("CARGO_FEATURE_GUEST_PAGE").is_none() {
        return;
    }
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
