//! `export` and `import`.

use std::path::PathBuf;
use std::process::ExitCode;

use super::lock::DataLock;
use crate::archive::{self, ExportOptions, import::ImportOptions};
use crate::{AppState, Config};

fn fail(msg: impl std::fmt::Display) -> ExitCode {
    eprintln!("parla-server: {msg}");
    ExitCode::from(1)
}

pub async fn export(
    config: Config,
    path: PathBuf,
    workspace: Option<String>,
    since: Option<String>,
    no_files: bool,
) -> ExitCode {
    let since = match since.as_deref().map(archive::parse_since).transpose() {
        Ok(s) => s,
        Err(e) => return fail(e),
    };
    // A snapshot is safe beside a running server: no exclusive lock.
    let state = match AppState::open(config) {
        Ok(s) => s,
        Err(e) => return fail(e),
    };
    let Some(org) = state.resolver.resolve(None, "/") else {
        return fail("no organisation");
    };
    let opts = ExportOptions {
        workspace,
        since,
        no_files,
        user: None,
        public_only: false,
    };
    match archive::export::export(org.storage.clone(), opts, path.clone()).await {
        Ok(m) => {
            let counts: Vec<String> = m
                .counts
                .iter()
                .filter(|(_, n)| **n > 0)
                .map(|(k, n)| format!("{k} {n}"))
                .collect();
            println!(
                "exported to {}: {}; {} blob(s)",
                path.display(),
                counts.join(", "),
                m.blobs
            );
            ExitCode::SUCCESS
        }
        Err(e) => fail(e),
    }
}

#[allow(clippy::too_many_arguments)]
pub async fn import(
    config: Config,
    path: PathBuf,
    format: &str,
    dry_run: bool,
    map_users: Option<PathBuf>,
    keep_roles: bool,
    approve_link_domains: bool,
    source: Option<String>,
) -> ExitCode {
    let _lock = match DataLock::acquire(&config.data_dir) {
        Ok(l) => l,
        Err(e) => return fail(e),
    };
    match format {
        "channel-json" => {
            let c = config.clone();
            let p = path.clone();
            return match tokio::task::spawn_blocking(move || {
                crate::channel_json::run(&c, &p, dry_run)
            })
            .await
            {
                Ok(Ok(report)) => {
                    println!("{report}");
                    ExitCode::SUCCESS
                }
                Ok(Err(e)) => fail(e),
                Err(e) => fail(e),
            };
        }
        "parla-archive" => {}
        other => {
            return fail(format!(
                "unknown --format `{other}` (parla-archive or channel-json)"
            ));
        }
    }
    let data_dir = config.data_dir.clone();
    let state = match AppState::open(config) {
        Ok(s) => s,
        Err(e) => return fail(e),
    };
    let Some(org) = state.resolver.resolve(None, "/") else {
        return fail("no organisation");
    };
    match archive::import::import(
        org.storage.clone(),
        data_dir,
        path,
        ImportOptions {
            dry_run,
            map_users,
            keep_roles,
            source,
            approve_link_domains,
        },
    )
    .await
    {
        Ok(r) => {
            print!("{}", r.summary());
            println!("done");
            ExitCode::SUCCESS
        }
        Err(e) => fail(e),
    }
}
