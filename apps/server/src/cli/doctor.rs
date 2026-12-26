//! `doctor`: checks that explain what is wrong. Exit code non-zero when any
//! check fails; warnings do not fail it.

use std::os::unix::fs::PermissionsExt;
use std::path::Path;

use rusqlite::{Connection, OpenFlags};

use super::backup::databases;
use super::lock::DataLock;
use super::settings::{self, Loaded};
use crate::store::{BINARY_LEVEL, latest_version, pending_versions};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Status {
    Ok,
    Warn,
    Fail,
}

pub struct Check {
    pub status: Status,
    pub name: &'static str,
    pub detail: String,
}

fn c(status: Status, name: &'static str, detail: impl Into<String>) -> Check {
    Check {
        status,
        name,
        detail: detail.into(),
    }
}

/// Runs every check against a loaded configuration.
pub fn run(l: &Loaded) -> Vec<Check> {
    let mut out = vec![];
    let cfg = &l.config;
    out.push(c(
        Status::Ok,
        "config",
        match &l.path {
            Some(p) => format!("{} (and the environment) parsed", p.display()),
            None => "no config file; defaults and the environment".to_owned(),
        },
    ));
    out.push(public_url(&cfg.public_url, l.listen.ip().is_loopback()));
    if !cfg.dev_tokens.is_empty() {
        out.push(c(
            Status::Warn,
            "dev tokens",
            "development tokens are enabled; do not use them in production",
        ));
    }
    out.extend(data_dir(
        &cfg.data_dir,
        cfg.storage.backend == crate::store::StorageBackend::Postgres,
    ));
    out.extend(encryption(cfg));
    out.extend(
        crate::store::pg_doctor::checks(&cfg.storage, &cfg.blobs)
            .into_iter()
            .map(|k| {
                c(
                    match k.level {
                        crate::store::pg_doctor::Level::Ok => Status::Ok,
                        crate::store::pg_doctor::Level::Warn => Status::Warn,
                        crate::store::pg_doctor::Level::Fail => Status::Fail,
                    },
                    k.name,
                    k.detail,
                )
            }),
    );
    out.push(mail(cfg));
    out.push(clock(&cfg.data_dir));
    out
}

fn public_url(url: &str, loopback_listen: bool) -> Check {
    let Ok(u) = url::Url::parse(url) else {
        return c(Status::Fail, "public url", format!("`{url}` is not a URL"));
    };
    if u.host_str().is_none() || !matches!(u.scheme(), "http" | "https") {
        return c(
            Status::Fail,
            "public url",
            "it must be http or https with a host",
        );
    }
    if u.query().is_some() || u.fragment().is_some() {
        return c(
            Status::Fail,
            "public url",
            "it must not have a query or fragment",
        );
    }
    let loopback = match u.host() {
        Some(url::Host::Domain(d)) => d == "localhost",
        Some(url::Host::Ipv4(a)) => a.is_loopback(),
        Some(url::Host::Ipv6(a)) => a.is_loopback(),
        None => false,
    };
    if u.scheme() == "http" && !loopback {
        return c(
            Status::Fail,
            "public url",
            "http is only allowed for loopback; terminate TLS at a reverse proxy and use https",
        );
    }
    if u.scheme() == "http" && !loopback_listen && loopback {
        return c(
            Status::Warn,
            "public url",
            "the URL is loopback but the server listens elsewhere",
        );
    }
    c(Status::Ok, "public url", url.to_owned())
}

fn data_dir(dir: &Path, on_postgres: bool) -> Vec<Check> {
    let mut out = vec![];
    let Ok(md) = std::fs::metadata(dir) else {
        out.push(c(
            Status::Warn,
            "data dir",
            format!(
                "{} does not exist yet; `init` or the first start creates it",
                dir.display()
            ),
        ));
        return out;
    };
    if !md.is_dir() {
        out.push(c(
            Status::Fail,
            "data dir",
            format!("{} is not a directory", dir.display()),
        ));
        return out;
    }
    let mode = md.permissions().mode() & 0o777;
    if mode & 0o007 != 0 {
        out.push(c(
            Status::Fail,
            "data dir permissions",
            format!("mode {mode:o}: other users can access it; run chmod 700"),
        ));
    } else if mode & 0o070 != 0 {
        out.push(c(
            Status::Warn,
            "data dir permissions",
            format!("mode {mode:o}: group access; 700 is recommended"),
        ));
    } else {
        out.push(c(
            Status::Ok,
            "data dir permissions",
            format!("mode {mode:o}"),
        ));
    }
    match DataLock::acquire(dir) {
        Ok(_l) => out.push(c(
            Status::Ok,
            "writable",
            "the directory is writable and no server holds it",
        )),
        Err(e) if e.contains("another parla-server") => {
            out.push(c(
                Status::Ok,
                "server",
                "a server is running on this directory (checks below are read-only)",
            ));
        }
        Err(e) => out.push(c(Status::Fail, "writable", e)),
    }
    let dbs = databases(dir).unwrap_or_default();
    if dbs.is_empty() && !on_postgres {
        out.push(c(
            Status::Warn,
            "database",
            "none yet; it is created at the first start",
        ));
    }
    for db in dbs {
        let name = db.file_name().unwrap().to_string_lossy().into_owned();
        match Connection::open_with_flags(&db, OpenFlags::SQLITE_OPEN_READ_ONLY) {
            Err(e) => out.push(c(Status::Fail, "database", format!("{name}: {e}"))),
            Ok(conn) => {
                let _ = conn.busy_timeout(std::time::Duration::from_secs(5));
                match conn.query_row("PRAGMA integrity_check", [], |r| r.get::<_, String>(0)) {
                    Ok(s) if s == "ok" => {
                        out.push(c(Status::Ok, "database integrity", format!("{name}: ok")))
                    }
                    Ok(s) => out.push(c(
                        Status::Fail,
                        "database integrity",
                        format!("{name}: {s}"),
                    )),
                    Err(e) => out.push(c(
                        Status::Fail,
                        "database integrity",
                        format!("{name}: {e}"),
                    )),
                }
                let meta: Option<(u32, u32)> = conn
                    .query_row(
                        "SELECT version, min_binary FROM schema_meta WHERE id = 1",
                        [],
                        |r| Ok((r.get(0)?, r.get(1)?)),
                    )
                    .ok();
                out.push(match meta {
                    None => c(Status::Warn, "migrations", format!("{name}: no schema yet")),
                    Some((_, min)) if min > BINARY_LEVEL => c(
                        Status::Fail,
                        "migrations",
                        format!(
                            "{name}: needs a newer binary (level {min}, this one is {BINARY_LEVEL})"
                        ),
                    ),
                    Some((v, _)) if v > latest_version() => c(
                        Status::Fail,
                        "migrations",
                        format!(
                            "{name}: schema {v} is newer than this binary ({})",
                            latest_version()
                        ),
                    ),
                    Some((v, _)) => match pending_versions(&conn) {
                        Err(e) => c(Status::Fail, "migrations", format!("{name}: {e}")),
                        Ok(p) if p.is_empty() => c(
                            Status::Ok,
                            "migrations",
                            format!("{name}: schema {v} is current"),
                        ),
                        Ok(p) => c(
                            Status::Warn,
                            "migrations",
                            format!(
                                "{name}: schema {v}, {} pending; run `parla-server migrate`",
                                p.len()
                            ),
                        ),
                    },
                });
            }
        }
    }
    // Blob store reachability: the directory can be created and written.
    let blobs = dir.join("files");
    let probe = blobs.join(".doctor-probe");
    let r = std::fs::create_dir_all(&blobs)
        .and_then(|()| std::fs::write(&probe, b"x"))
        .and_then(|()| std::fs::remove_file(&probe));
    out.push(match r {
        Ok(()) => c(
            Status::Ok,
            "blob store",
            format!("{} is writable", blobs.display()),
        ),
        Err(e) => c(
            Status::Fail,
            "blob store",
            format!("{}: {e}", blobs.display()),
        ),
    });
    out
}

fn clock(dir: &Path) -> Check {
    let now_us = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_micros() as u64);
    let year_2024 = 1_704_067_200_000_000u64;
    if now_us < year_2024 {
        return c(
            Status::Fail,
            "clock",
            "the system clock is before 2024; set it before starting",
        );
    }
    let newest = databases(dir)
        .unwrap_or_default()
        .iter()
        .filter_map(|db| Connection::open_with_flags(db, OpenFlags::SQLITE_OPEN_READ_ONLY).ok())
        .filter_map(|conn| {
            conn.query_row("SELECT MAX(created) FROM events", [], |r| {
                r.get::<_, Option<i64>>(0)
            })
            .ok()
            .flatten()
        })
        .max();
    match newest {
        Some(n) if n as u64 > now_us + 86_400_000_000 => c(
            Status::Warn,
            "clock",
            "the newest stored event is more than a day in the future; the clock may have gone backwards",
        ),
        _ => c(Status::Ok, "clock", "plausible"),
    }
}

/// Mail: the shape of the settings only; it never connects (use
/// `parla-server admin test-mail`).
fn mail(cfg: &crate::Config) -> Check {
    use crate::auth::smtp::MailEncryption;
    let Some(m) = &cfg.mail else {
        return c(
            Status::Ok,
            "mail",
            "off (no mail.host); invitations by email, resets and digests are unavailable",
        );
    };
    if let Err(e) = m.validate() {
        return c(Status::Fail, "mail", e);
    }
    let local = m.host == "localhost"
        || m.host
            .parse::<std::net::IpAddr>()
            .is_ok_and(|ip| ip.is_loopback());
    if m.encryption == MailEncryption::None && !local && m.username.is_some() {
        return c(
            Status::Warn,
            "mail",
            "credentials would cross the network unencrypted; use mail.encryption = starttls or tls",
        );
    }
    c(
        Status::Ok,
        "mail",
        format!(
            "{}:{} ({:?}); not contacted, try `parla-server admin test-mail <address>`",
            m.host, m.port, m.encryption
        ),
    )
}

/// Prints the checks; true when none failed.
pub fn report(checks: &[Check]) -> bool {
    let mut ok = true;
    for k in checks {
        let tag = match k.status {
            Status::Ok => "ok  ",
            Status::Warn => "warn",
            Status::Fail => {
                ok = false;
                "FAIL"
            }
        };
        println!("[{tag}] {}: {}", k.name, k.detail);
    }
    ok
}

/// `config check`: parse and validate only.
pub fn config_check(explicit: Option<&Path>) -> Result<Loaded, String> {
    settings::load(explicit, &settings::process_env)
}

/// Encryption at rest: on or off, the data keys, and the mix of encrypted and
/// plain blobs and secrets (read from the files, never needing a key).
fn encryption(cfg: &crate::Config) -> Vec<Check> {
    let mut out = vec![];
    let on = cfg.encryption.master_key.is_some();
    out.push(if on {
        c(
            Status::Ok,
            "encryption at rest",
            "on (master key configured)",
        )
    } else {
        c(
            Status::Ok,
            "encryption at rest",
            "off (set encryption.master_key to turn it on)",
        )
    });
    let db = cfg.data_dir.join("org.db");
    let pg = cfg
        .storage
        .postgres
        .as_ref()
        .filter(|_| cfg.storage.backend == crate::store::StorageBackend::Postgres);
    let keys = match pg {
        _ if !on => None,
        Some(p) => Some(crate::crypt::inspect_pg(
            p,
            cfg.encryption.master_key.as_ref().expect("checked"),
            &cfg.encryption.previous_master_keys,
        )),
        None if db.is_file() => Some(crate::crypt::inspect(
            &db,
            cfg.encryption.master_key.as_ref().expect("checked"),
            &cfg.encryption.previous_master_keys,
        )),
        None => None,
    };
    if let (true, Some(keys)) = (on, keys) {
        match keys {
            Ok(s) if s.under_previous_master > 0 => out.push(c(
                Status::Warn,
                "encryption keys",
                format!(
                    "{} data key(s) are wrapped under a previous master key; run `parla-server admin rotate-key`",
                    s.under_previous_master
                ),
            )),
            Ok(s) => out.push(c(
                Status::Ok,
                "encryption keys",
                format!("{} generation(s), current {}", s.generations, s.current),
            )),
            Err(e) => out.push(c(Status::Fail, "encryption keys", e)),
        }
    }
    if let Ok(n) = crate::blob::DiskBlobStore::census(cfg.data_dir.join("files"))
        && n.encrypted + n.plain > 0
    {
        let status = if on && n.plain > 0 {
            Status::Warn
        } else {
            Status::Ok
        };
        let hint = if on && n.plain > 0 {
            "; `parla-server admin rotate-key` encrypts the plain ones"
        } else {
            ""
        };
        out.push(c(
            status,
            "blobs",
            format!("{} encrypted, {} plain{hint}", n.encrypted, n.plain),
        ));
    }
    out
}
