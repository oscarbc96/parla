//! `doctor` checks and `migrate` for the PostgreSQL back end and the object store. Everything here talks to
//! the network, so it runs on its own thread: the blocking PostgreSQL client
//! cannot start inside an async context.

use super::StorageBackend;
use super::latest_pg_version;
use crate::Config;
use crate::blob::BlobsConfig;
use crate::store::SqlStorage;
use crate::store::StoreError;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Level {
    Ok,
    Warn,
    Fail,
}

pub struct Finding {
    pub level: Level,
    pub name: &'static str,
    pub detail: String,
}

fn f(level: Level, name: &'static str, detail: impl Into<String>) -> Finding {
    Finding {
        level,
        name,
        detail: detail.into(),
    }
}

/// Checks of the database and object store settings.
pub fn checks(cfg: &Config) -> Vec<Finding> {
    let cfg = cfg.clone();
    std::thread::scope(|s| {
        s.spawn(|| checks_here(&cfg))
            .join()
            .unwrap_or_else(|_| vec![f(Level::Fail, "storage", "the check panicked")])
    })
}

fn checks_here(cfg: &Config) -> Vec<Finding> {
    let mut out = vec![];
    match (cfg.storage.backend, &cfg.storage.postgres) {
        (StorageBackend::Postgres, Some(pg)) => {
            let target = pg.describe();
            match SqlStorage::open_pg(
                pg,
                crate::store::OpenOptions {
                    migrate: false,
                    ..Default::default()
                },
            ) {
                Ok(s) => {
                    let version = s
                        .pg_pool()
                        .and_then(|p| p.server_version().ok())
                        .unwrap_or_default();
                    out.push(f(
                        Level::Ok,
                        "postgres",
                        format!("{target} answers (server {version}), schema {} current", latest_pg_version()),
                    ));
                }
                Err(StoreError::NeedsMigration { current, latest }) => out.push(f(
                    Level::Warn,
                    "postgres",
                    format!("{target} answers; its schema is at {current}, latest is {latest}; run `parla-server migrate`"),
                )),
                Err(e) => out.push(f(Level::Fail, "postgres", format!("{target}: {e}"))),
            }
            if !pg.tls {
                out.push(f(
                    Level::Warn,
                    "postgres tls",
                    "TLS to the database is off; use it unless the network is trusted",
                ));
            }
            out.push(f(
                Level::Ok,
                "postgres backup",
                "back up the database with PostgreSQL's own tools (pg_dump and pg_restore, or physical backups); `parla-server backup` does not read it",
            ));
        }
        (StorageBackend::Postgres, None) => out.push(f(
            Level::Fail,
            "postgres",
            "storage.backend is postgres but storage.postgres_url is not set",
        )),
        (StorageBackend::Sqlite, _) => {}
    }
    if let BlobsConfig::S3(s3) = &cfg.blobs {
        use crate::blob::BlobStore;
        let target = format!(
            "{} bucket {}{}",
            s3.endpoint,
            s3.bucket,
            if s3.prefix.is_empty() {
                String::new()
            } else {
                format!(" prefix {}", s3.prefix)
            }
        );
        match crate::blob::S3BlobStore::new(s3.clone(), None) {
            // A missing object answers 404 with valid credentials, 403 without.
            Ok(store) => match store.exists(&"0".repeat(64)) {
                Ok(_) => out.push(f(
                    Level::Ok,
                    "object store",
                    format!("{target} reachable, credentials accepted"),
                )),
                Err(e) => out.push(f(Level::Fail, "object store", format!("{target}: {e}"))),
            },
            Err(e) => out.push(f(Level::Fail, "object store", e)),
        }
        if s3.endpoint.starts_with("http://") {
            out.push(f(
                Level::Warn,
                "object store tls",
                "the object store is reached without TLS; use https unless the network is trusted",
            ));
        }
    }
    out
}

/// `migrate` for PostgreSQL: `Ok(true)` when the schema is current.
pub fn migrate(cfg: &Config, check: bool) -> Result<(String, bool), String> {
    let Some(pg) = cfg.storage.postgres.clone() else {
        return Err("storage.postgres_url is not set".into());
    };
    std::thread::scope(|s| {
        s.spawn(|| {
            let latest = latest_pg_version();
            let opened = SqlStorage::open_pg(
                &pg,
                crate::store::OpenOptions {
                    migrate: !check,
                    ..Default::default()
                },
            );
            match opened {
                Ok(s) => {
                    let i = s.schema_info().map_err(|e| e.to_string())?;
                    Ok((
                        format!("schema {}, latest {latest}", i.version),
                        i.version == latest,
                    ))
                }
                Err(StoreError::NeedsMigration { current, latest }) => {
                    Ok((format!("schema {current}, latest {latest}"), false))
                }
                Err(e) => Err(e.to_string()),
            }
        })
        .join()
        .unwrap_or_else(|_| Err("the migration panicked".into()))
    })
}
