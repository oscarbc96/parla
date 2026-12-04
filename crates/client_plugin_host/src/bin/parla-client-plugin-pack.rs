//! Packs the official plugins into `.parlaclientplugin` files and writes the index
//! the app embeds at build time: `mise run client-plugins:package`.
//!
//! Usage: `parla-client-plugin-pack --out <dir> --wasm-dir <dir> <plugin-dir>...`
//! Each plugin folder is `plugins/client/<id>` (its `plugin.toml` names the id and
//! version); its component is `<wasm-dir>/<id>.wasm`.

use std::path::{Path, PathBuf};
use std::process::ExitCode;

use client_plugin_host::manifest::{ManifestSource, parse};
use client_plugin_host::package::{PackageError, pack_source};
use serde::Serialize;
use sha2::{Digest, Sha256};

#[derive(Serialize)]
struct Entry {
    id: String,
    version: String,
    file: String,
    sha256: String,
}

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("parla-client-plugin-pack: {e}");
            ExitCode::FAILURE
        }
    }
}

fn run() -> Result<(), String> {
    let mut out = None;
    let mut wasm_dir = None;
    let mut dirs = Vec::new();
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--out" => out = args.next().map(PathBuf::from),
            "--wasm-dir" => wasm_dir = args.next().map(PathBuf::from),
            other if other.starts_with('-') => return Err(format!("unknown option {other}")),
            other => dirs.push(PathBuf::from(other)),
        }
    }
    let out = out.ok_or("missing --out")?;
    let wasm_dir = wasm_dir.ok_or("missing --wasm-dir")?;
    if dirs.is_empty() {
        return Err("no plugin folders".into());
    }
    std::fs::create_dir_all(&out).map_err(|e| e.to_string())?;

    let mut entries = Vec::new();
    for dir in dirs {
        entries.push(pack_one(&dir, &wasm_dir, &out)?);
    }
    entries.sort_by(|a, b| a.id.cmp(&b.id));
    let json = serde_json::to_string_pretty(&entries).map_err(|e| e.to_string())?;
    std::fs::write(out.join("index.json"), format!("{json}\n")).map_err(|e| e.to_string())?;
    println!("{}", out.join("index.json").display());
    Ok(())
}

fn pack_one(dir: &Path, wasm_dir: &Path, out: &Path) -> Result<Entry, String> {
    let toml_path = dir.join("plugin.toml");
    let source =
        std::fs::read_to_string(&toml_path).map_err(|e| format!("{}: {e}", toml_path.display()))?;
    let manifest = parse(&source, ManifestSource::Package)
        .map_err(|e| format!("{}: {e}", toml_path.display()))?;
    let id = manifest.id.as_str().to_owned();
    let version = manifest.version.to_string();
    let wasm = wasm_dir.join(format!("{id}.wasm"));
    let bytes = pack_source(dir, &wasm).map_err(|e| pack_error(dir, e))?;
    let file = format!("{id}-{version}.parlaclientplugin");
    std::fs::write(out.join(&file), &bytes).map_err(|e| e.to_string())?;
    let sha256 = Sha256::digest(&bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    Ok(Entry {
        id,
        version,
        file,
        sha256,
    })
}

fn pack_error(dir: &Path, e: PackageError) -> String {
    format!("{}: {e}", dir.display())
}
