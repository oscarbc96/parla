//! The `parla-server` command line (spec 10.1).

pub mod admin;
pub mod archive_cmds;
pub mod backup;
pub mod doctor;
pub mod lock;
pub mod settings;

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use clap::{Parser, Subcommand};

use crate::store::{
    BINARY_LEVEL, OpenOptions, SqliteStorage, Storage, latest_version, pending_versions,
};
use crate::{Config, Server, ServerBuilder};
use lock::{DataLock, make_private_dir};

#[derive(Parser, Debug)]
#[command(
    name = "parla-server",
    version,
    about = "Parla chat server",
    long_about = "Parla chat server. With no subcommand it runs `serve`.\n\
                  Configuration: a TOML file (--config, PARLA_SERVER_CONFIG, ./parla-server.toml) \
                  and PARLA_SERVER_* environment variables, which win."
)]
pub struct Cli {
    /// The configuration file.
    #[arg(long, global = true)]
    pub config: Option<PathBuf>,
    #[command(subcommand)]
    pub command: Option<Cmd>,
}

#[derive(Subcommand, Debug)]
pub enum Cmd {
    /// Write a commented configuration file and create the data directory.
    Init {
        /// Overwrite an existing configuration file.
        #[arg(long)]
        force: bool,
        #[arg(long)]
        listen: Option<String>,
        #[arg(long)]
        public_url: Option<String>,
        #[arg(long)]
        data_dir: Option<String>,
    },
    /// Run the server.
    Serve {
        /// Refuse to start when the database needs migrations.
        #[arg(long)]
        no_migrate: bool,
    },
    /// Apply pending migrations and exit.
    Migrate {
        /// Only report: exit 0 when current, 4 when migrations are pending.
        #[arg(long)]
        check: bool,
    },
    /// Write a consistent snapshot (safe while the server runs).
    Backup {
        path: PathBuf,
        #[arg(long, value_enum, default_value = "copy")]
        blobs: backup::BlobMode,
    },
    /// Restore a backup into the data directory.
    Restore {
        path: PathBuf,
        /// Replace a data directory that is not empty.
        #[arg(long)]
        force: bool,
    },
    /// Manage users with the server stopped.
    Admin {
        #[command(subcommand)]
        cmd: admin::AdminCmd,
    },
    /// Check configuration, permissions, database, blob store, clock and URL.
    Doctor,
    /// Configuration commands.
    Config {
        #[command(subcommand)]
        cmd: ConfigCmd,
    },
    /// Print the version.
    Version,
    /// Internal: reads the text of the file on stdin, in a resource-limited
    /// child process the server starts for every extraction.
    #[command(name = "extract-child", hide = true)]
    ExtractChild {
        #[arg(long, default_value = "")]
        mime: String,
        #[arg(long, default_value = "")]
        name: String,
    },
    /// Write a portable, versioned archive of the organisation (a directory,
    /// or a `.tar` when the path ends in `.tar`). Safe while the server runs.
    Export {
        path: PathBuf,
        /// Only this workspace.
        #[arg(long)]
        workspace: Option<String>,
        /// Only messages from this time (microseconds or RFC 3339).
        #[arg(long)]
        since: Option<String>,
        /// Leave files, attachments and image emoji out.
        #[arg(long)]
        no_files: bool,
    },
    /// Import an archive (or, with `--format channel-json`, a folder or zip of
    /// per-channel day files) into the organisation. Stop the server first.
    Import {
        path: PathBuf,
        /// `parla-archive` (the default) or `channel-json`.
        #[arg(long, default_value = "parla-archive")]
        format: String,
        /// Check everything, write nothing.
        #[arg(long)]
        dry_run: bool,
        /// A JSON file mapping source users (id, email or handle) to local ones.
        #[arg(long)]
        map_users: Option<PathBuf>,
        /// Keep the roles of the archive for accounts the import creates
        /// (everyone is a plain member otherwise).
        #[arg(long)]
        keep_roles: bool,
        /// Keep the approved state of the archive's link domains (they
        /// arrive pending otherwise).
        #[arg(long)]
        approve_link_domains: bool,
        /// The label the import records its id mapping under (the default
        /// derives from the archive's content).
        #[arg(long)]
        source: Option<String>,
    },
}

#[derive(Subcommand, Debug)]
pub enum ConfigCmd {
    /// Parse the file and environment and report errors.
    Check,
}

fn fail(msg: impl std::fmt::Display) -> ExitCode {
    eprintln!("parla-server: {msg}");
    ExitCode::from(1)
}

/// Entry point of the binary.
pub async fn main_with(args: impl IntoIterator<Item = String>) -> ExitCode {
    main_with_builder(args, |b| b).await
}

/// [`main_with`] for a custom build. Every command runs as it does there, and
/// `serve` builds its server through [`Server::builder`] after `customise` has
/// changed it, so a custom build replaces seams without copying `serve`.
///
/// The binary still has to handle the extraction child before it starts a
/// runtime, as `examples/custom.rs` does.
pub async fn main_with_builder(
    args: impl IntoIterator<Item = String>,
    customise: impl FnOnce(ServerBuilder) -> ServerBuilder,
) -> ExitCode {
    let cli = match Cli::try_parse_from(args) {
        Ok(c) => c,
        Err(e) => {
            let code = if e.use_stderr() { 2 } else { 0 };
            let _ = e.print();
            return ExitCode::from(code);
        }
    };
    let cfg_path = cli.config.as_deref();
    match cli.command.unwrap_or(Cmd::Serve { no_migrate: false }) {
        Cmd::Version => {
            println!(
                "parla-server {} (protocol {}, schema {}, binary level {})",
                env!("CARGO_PKG_VERSION"),
                protocol::PROTOCOL_VERSION,
                latest_version(),
                BINARY_LEVEL
            );
            ExitCode::SUCCESS
        }
        Cmd::ExtractChild { mime, name } => crate::extract::isolate::child_main(&[
            format!("--mime={mime}"),
            format!("--name={name}"),
        ]),
        Cmd::Init {
            force,
            listen,
            public_url,
            data_dir,
        } => init(cfg_path, force, listen, public_url, data_dir),
        Cmd::Config {
            cmd: ConfigCmd::Check,
        } => match doctor::config_check(cfg_path) {
            Ok(l) => {
                match &l.path {
                    Some(p) => println!("{}: ok", p.display()),
                    None => println!("no config file; defaults and the environment: ok"),
                }
                ExitCode::SUCCESS
            }
            Err(e) => {
                eprintln!("parla-server: {e}");
                ExitCode::from(2)
            }
        },
        other => {
            let loaded = match settings::load(cfg_path, &settings::process_env) {
                Ok(l) => l,
                Err(e) => {
                    eprintln!("parla-server: {e}");
                    return ExitCode::from(2);
                }
            };
            run_loaded(other, loaded, customise).await
        }
    }
}

async fn run_loaded(
    cmd: Cmd,
    l: settings::Loaded,
    customise: impl FnOnce(ServerBuilder) -> ServerBuilder,
) -> ExitCode {
    let data = l.config.data_dir.clone();
    match cmd {
        Cmd::Serve { no_migrate } => serve(l, no_migrate, customise).await,
        Cmd::Doctor => {
            let ok = doctor::report(&doctor::run(&l));
            if ok {
                ExitCode::SUCCESS
            } else {
                ExitCode::from(1)
            }
        }
        Cmd::Migrate { check }
            if l.config.storage.backend == crate::store::StorageBackend::Postgres =>
        {
            match crate::store::pg_doctor::migrate(&l.config.storage, check) {
                Ok((text, current)) => {
                    println!("postgres {text}");
                    if current || !check {
                        ExitCode::SUCCESS
                    } else {
                        ExitCode::from(4)
                    }
                }
                Err(e) => fail(e),
            }
        }
        Cmd::Migrate { check } => migrate(&data, check),
        Cmd::Backup { .. } | Cmd::Restore { .. }
            if l.config.storage.backend == crate::store::StorageBackend::Postgres =>
        {
            fail(
                "storage.backend = postgres: back up and restore the database with PostgreSQL's own tools (pg_dump and pg_restore, or physical backups), and the files directory with the file system; `parla-server export` and `import` move an organisation between back ends",
            )
        }
        Cmd::Backup { path, blobs } => match backup::backup(&data, &path, blobs) {
            Ok(m) => {
                println!(
                    "backup written to {}: {} database(s), blobs {}",
                    path.display(),
                    m.databases.len(),
                    m.blobs
                );
                ExitCode::SUCCESS
            }
            Err(e) => fail(e),
        },
        Cmd::Restore { path, force } => restore(&data, &path, force),
        Cmd::Export {
            path,
            workspace,
            since,
            no_files,
        } => archive_cmds::export(l.config, path, workspace, since, no_files).await,
        Cmd::Import {
            path,
            format,
            dry_run,
            map_users,
            keep_roles,
            approve_link_domains,
            source,
        } => {
            archive_cmds::import(
                l.config,
                path,
                &format,
                dry_run,
                map_users,
                keep_roles,
                approve_link_domains,
                source,
            )
            .await
        }
        Cmd::Admin {
            cmd: admin::AdminCmd::TestMail { to },
        } => test_mail(&l.config, &to).await,
        Cmd::Admin { cmd } => match admin::run(&l.config, cmd) {
            Ok(()) => ExitCode::SUCCESS,
            Err(e) => fail(e),
        },
        Cmd::Init { .. } | Cmd::Version | Cmd::Config { .. } | Cmd::ExtractChild { .. } => {
            unreachable!("handled before the configuration is loaded")
        }
    }
}

/// `admin test-mail`: one message, delivered now (no queue), so the
/// operator sees the real error.
async fn test_mail(cfg: &Config, to: &str) -> ExitCode {
    use crate::auth::smtp::SmtpMailer;
    let Some(m) = cfg.mail.clone() else {
        return fail("mail is not configured (set mail.host and mail.from)");
    };
    let mailer = SmtpMailer::new(m, std::sync::Arc::new(crate::store::SystemClock));
    let mail = crate::auth::templates::test_message(crate::lang::Lang::En).to(to);
    match mailer.send_now(&mail).await {
        Ok(()) => {
            println!("test message accepted by {}", mailer.config().host);
            ExitCode::SUCCESS
        }
        Err(e) => fail(e),
    }
}

fn init(
    path: Option<&Path>,
    force: bool,
    listen: Option<String>,
    public_url: Option<String>,
    data_dir: Option<String>,
) -> ExitCode {
    let file = path
        .map(Path::to_owned)
        .or_else(|| {
            std::env::var("PARLA_SERVER_CONFIG")
                .ok()
                .filter(|v| !v.is_empty())
                .map(PathBuf::from)
        })
        .unwrap_or_else(|| PathBuf::from("parla-server.toml"));
    if file.exists() && !force {
        return fail(format!(
            "{} exists; use --force to overwrite it",
            file.display()
        ));
    }
    let mut over: BTreeMap<&str, String> = BTreeMap::new();
    if let Some(v) = listen {
        over.insert("server.listen", v);
    }
    if let Some(v) = public_url {
        over.insert("server.public_url", v);
    }
    let data_value = data_dir.unwrap_or_else(|| "parla-data".to_owned());
    over.insert("server.data_dir", data_value.clone());
    let text = settings::template(&over);
    if let Some(dir) = file.parent().filter(|d| !d.as_os_str().is_empty())
        && let Err(e) = std::fs::create_dir_all(dir)
    {
        return fail(format!("{}: {e}", dir.display()));
    }
    {
        use std::io::Write;
        use std::os::unix::fs::OpenOptionsExt;
        let r = std::fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .mode(0o600)
            .open(&file)
            .and_then(|mut f| f.write_all(text.as_bytes()));
        if let Err(e) = r {
            return fail(format!("{}: {e}", file.display()));
        }
    }
    // Validate what was written, and create the data directory as the loader
    // will resolve it (relative to the file).
    let loaded = match settings::load(Some(&file), &|k| {
        if k.starts_with("PARLA_SERVER_") && k != "PARLA_SERVER_CONFIG" {
            None
        } else {
            std::env::var(k).ok()
        }
    }) {
        Ok(l) => l,
        Err(e) => return fail(format!("the generated file is not valid: {e}")),
    };
    if let Err(e) = make_private_dir(&loaded.config.data_dir) {
        return fail(format!("{}: {e}", loaded.config.data_dir.display()));
    }
    println!("wrote {}", file.display());
    println!("created {} (mode 0700)", loaded.config.data_dir.display());
    println!(
        "next: `parla-server doctor`, then `parla-server admin create-owner` or `parla-server serve`"
    );
    ExitCode::SUCCESS
}

fn migrate(data: &Path, check: bool) -> ExitCode {
    let db = data.join("org.db");
    let latest = latest_version();
    if check {
        if !db.exists() {
            println!("no database yet; it will be created at schema {latest}");
            return ExitCode::from(4);
        }
        let conn = match rusqlite::Connection::open_with_flags(
            &db,
            rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
        ) {
            Ok(c) => c,
            Err(e) => return fail(format!("{}: {e}", db.display())),
        };
        let meta: Option<(u32, u32)> = conn
            .query_row(
                "SELECT version, min_binary FROM schema_meta WHERE id = 1",
                [],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .ok();
        let (v, min) = meta.unwrap_or((0, 0));
        let pending = match pending_versions(&conn) {
            Ok(p) => p.len(),
            Err(e) => return fail(format!("{}: {e}", db.display())),
        };
        println!(
            "schema {v}, latest {latest}, {pending} pending, compatibility level {min} \
             (this binary: {BINARY_LEVEL})"
        );
        if min > BINARY_LEVEL || v > latest {
            return fail(
                "the database is newer than this binary; restore a backup or use a newer binary",
            );
        }
        return if pending == 0 {
            ExitCode::SUCCESS
        } else {
            ExitCode::from(4)
        };
    }
    let _lock = match DataLock::acquire(data) {
        Ok(l) => l,
        Err(e) => return fail(e),
    };
    let before =
        rusqlite::Connection::open_with_flags(&db, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)
            .ok()
            .and_then(|c| {
                c.query_row("SELECT version FROM schema_meta WHERE id = 1", [], |r| {
                    r.get::<_, u32>(0)
                })
                .ok()
            })
            .unwrap_or(0);
    match SqliteStorage::open(&db, OpenOptions::default()) {
        Ok(s) => {
            let after = s.schema_info().map(|i| i.version).unwrap_or(latest);
            println!("schema {before} -> {after}");
            ExitCode::SUCCESS
        }
        Err(e) => fail(e),
    }
}

fn restore(data: &Path, src: &Path, force: bool) -> ExitCode {
    let _lock = match DataLock::acquire(data) {
        Ok(l) => l,
        Err(e) => return fail(e),
    };
    let (m, dbs) = match backup::restore(src, data, force) {
        Ok(v) => v,
        Err(e) => return fail(e),
    };
    // A restored log is a new history: clients see a new epoch and reset.
    for db in &dbs {
        match SqliteStorage::open(db, OpenOptions::default()) {
            Ok(s) => {
                if let Err(e) = s.rotate_epoch() {
                    return fail(e);
                }
            }
            Err(e) => return fail(format!("{}: {e}", db.display())),
        }
    }
    println!("restored {} database(s) from {}", dbs.len(), src.display());
    if m.blobs != "copy" {
        println!(
            "blobs were not part of the backup ({}); put them back under the data directory before starting",
            m.blobs
        );
    }
    ExitCode::SUCCESS
}

async fn serve(
    l: settings::Loaded,
    no_migrate: bool,
    customise: impl FnOnce(ServerBuilder) -> ServerBuilder,
) -> ExitCode {
    let settings::Loaded {
        listen, mut config, ..
    } = l;
    config.migrate = !no_migrate;
    let metrics_listen = config.ops.metrics_listen;
    let _lock = match DataLock::acquire(&config.data_dir) {
        Ok(l) => l,
        Err(e) => return fail(e),
    };
    let (public, data) = (config.public_url.clone(), config.data_dir.clone());
    let server = match customise(Server::builder(config)).build() {
        Ok(s) => s,
        Err(e) => return fail(e),
    };
    let state = server.state().clone();
    // Files are read for text in a child process of this binary when it can
    // be found again; otherwise in process.
    if let Some(child) = crate::extract::isolate::ChildProcess::current() {
        state.jobs.set_extractor(std::sync::Arc::new(child));
    } else {
        // Not even plain text may be read by a parser that has no process of
        // its own to crash in, so PDF and zipped files are simply not indexed.
        state
            .jobs
            .set_extractor(std::sync::Arc::new(crate::extract::isolate::InProcessText));
        state.ops.log.warn(
            "this binary cannot be started again, so PDF and office files are not read for content search (only plain text is)",
            &[],
        );
    }
    let listener = match tokio::net::TcpListener::bind(listen).await {
        Ok(l) => l,
        Err(e) => return fail(format!("cannot listen on {listen}: {e}")),
    };
    let bound = listener.local_addr().unwrap_or(listen);
    state.ops.log.info(
        "listening",
        &[
            ("addr", &bound.to_string()),
            ("public_url", &public),
            ("data_dir", &data.display().to_string()),
            ("version", env!("CARGO_PKG_VERSION")),
        ],
    );
    if let Some(addr) = metrics_listen {
        match tokio::net::TcpListener::bind(addr).await {
            Ok(ml) => {
                state
                    .ops
                    .log
                    .info("metrics listening", &[("addr", &addr.to_string())]);
                let app = crate::ops::http::metrics_app(state.clone());
                tokio::spawn(async move {
                    let _ = axum::serve(ml, app).await;
                });
            }
            Err(e) => return fail(format!("cannot listen for metrics on {addr}: {e}")),
        }
    }
    let shutdown = async {
        use tokio::signal::unix::{SignalKind, signal};
        match (
            signal(SignalKind::terminate()),
            signal(SignalKind::interrupt()),
        ) {
            (Ok(mut term), Ok(mut int)) => {
                tokio::select! { _ = term.recv() => {}, _ = int.recv() => {} }
            }
            _ => {
                let _ = tokio::signal::ctrl_c().await;
            }
        }
    };
    let log_state = state.clone();
    let shutdown = async move {
        shutdown.await;
        // From now on a reader that ends badly was cut short, not at fault.
        crate::extract::isolate::set_shutting_down(true);
    };
    let r = server.serve_with_shutdown(listener, shutdown).await;
    match r {
        Ok(()) => {
            log_state.ops.log.info("stopped", &[]);
            ExitCode::SUCCESS
        }
        Err(e) => fail(e),
    }
}
