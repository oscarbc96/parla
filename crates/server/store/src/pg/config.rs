//! Settings of the storage engine: SQLite (the default) or PostgreSQL.
//! The server always uses the in-process event bus; two server processes on one
//! database are not supported.

use std::str::FromStr;
use std::sync::Arc;
use std::time::Duration;

use super::client::Client;

/// Defaults of what the connection string leaves out.
const CONNECT: Duration = Duration::from_secs(10);
const TCP_USER: Duration = Duration::from_secs(30);
const KEEPALIVE_IDLE: Duration = Duration::from_secs(30);
const KEEPALIVE_INTERVAL: Duration = Duration::from_secs(10);
const KEEPALIVE_RETRIES: u32 = 3;

/// Which storage engine holds the organisation's data.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum StorageBackend {
    /// One SQLite file in the data directory.
    #[default]
    Sqlite,
    /// PostgreSQL.
    Postgres,
}

#[derive(Clone, Debug, Default)]
pub struct StorageConfig {
    pub backend: StorageBackend,
    pub postgres: Option<PostgresConfig>,
}

/// Connection settings of the organisation's PostgreSQL database.
#[derive(Clone)]
pub struct PostgresConfig {
    url: String,
    /// Most connections this server opens.
    pub pool: usize,
    /// TLS verified against the system roots; `false` for a plain connection.
    pub tls: bool,
}

impl std::fmt::Debug for PostgresConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PostgresConfig")
            .field("target", &self.describe())
            .field("pool", &self.pool)
            .field("tls", &self.tls)
            .finish()
    }
}

impl PostgresConfig {
    /// Checks the connection string (no connection is made).
    pub fn new(url: &str, pool: usize, tls: bool) -> Result<Self, String> {
        // The error of the parser never repeats the string, which holds the password.
        postgres::Config::from_str(url)
            .map_err(|_| "storage.postgres_url: not a valid connection string".to_owned())?;
        if pool == 0 {
            return Err("storage.postgres_pool: must be at least 1".into());
        }
        Ok(Self {
            url: url.to_owned(),
            pool,
            tls,
        })
    }

    /// `host:port/database` for logs and `doctor`; never the password.
    pub fn describe(&self) -> String {
        let Ok(c) = postgres::Config::from_str(&self.url) else {
            return "postgres".into();
        };
        let host = c
            .get_hosts()
            .first()
            .map(|h| match h {
                postgres::config::Host::Tcp(h) => h.clone(),
                #[cfg(unix)]
                postgres::config::Host::Unix(p) => p.display().to_string(),
            })
            .unwrap_or_default();
        let port = c.get_ports().first().copied().unwrap_or(5432);
        format!("{host}:{port}/{}", c.get_dbname().unwrap_or_default())
    }

    /// The same settings on another database (one database per organisation:
    /// the name comes from the organisation resolver).
    pub fn with_database(&self, db: &str) -> Result<Self, String> {
        let mut c = postgres::Config::from_str(&self.url)
            .map_err(|_| "not a valid connection string".to_owned())?;
        c.dbname(db);
        Ok(Self {
            url: render(&c),
            ..self.clone()
        })
    }

    // rustls 0.23.48 deprecates the ring provider (no post-quantum groups); the server stays on ring.
    #[allow(deprecated)]
    fn tls_config() -> Arc<rustls::ClientConfig> {
        let roots = rustls::RootCertStore {
            roots: webpki_roots::TLS_SERVER_ROOTS.to_vec(),
        };
        Arc::new(
            rustls::ClientConfig::builder_with_provider(Arc::new(
                rustls::crypto::ring::default_provider(),
            ))
            .with_safe_default_protocol_versions()
            .expect("ring supports the default protocol versions")
            .with_root_certificates(roots)
            .with_no_client_auth(),
        )
    }

    /// The connection string with the store's connect and TCP defaults where
    /// it names none of its own.
    fn settings(&self) -> Result<tokio_postgres::Config, String> {
        let mut c =
            tokio_postgres::Config::from_str(&self.url).map_err(|_| "bad url".to_owned())?;
        if c.get_connect_timeout().is_none() {
            c.connect_timeout(CONNECT);
        }
        if c.get_tcp_user_timeout().is_none() {
            c.tcp_user_timeout(TCP_USER);
        }
        // The key/value form allows spaces around the sign.
        let names = |key: &str| {
            self.url
                .match_indices(key)
                .any(|(at, _)| self.url[at + key.len()..].trim_start().starts_with('='))
        };
        if !names("keepalives_idle") {
            c.keepalives_idle(KEEPALIVE_IDLE);
        }
        if !names("keepalives_interval") {
            c.keepalives_interval(KEEPALIVE_INTERVAL);
        }
        if !names("keepalives_retries") {
            c.keepalives_retries(KEEPALIVE_RETRIES);
        }
        Ok(c)
    }

    /// A connection of the store: every call on it has a deadline.
    pub(crate) fn client(&self) -> Result<Client, String> {
        let cfg = self.settings()?;
        // `connect_timeout` is per host; 0 means none, so keep the default.
        let each = cfg
            .get_connect_timeout()
            .copied()
            .filter(|d| !d.is_zero())
            .unwrap_or(CONNECT);
        let limit = each * u32::try_from(cfg.get_hosts().len().max(1)).unwrap_or(1);
        let r = if self.tls {
            Client::connect(
                &cfg,
                tokio_postgres_rustls::MakeRustlsConnect::new((*Self::tls_config()).clone()),
                limit,
            )
        } else {
            Client::connect(&cfg, tokio_postgres::NoTls, limit)
        };
        r.map_err(|e| {
            let why = e.as_db_error().map_or("could not connect", |d| d.message());
            format!("postgres {}: {why}", self.describe())
        })
    }

    /// A plain `postgres` client, for tools and tests that set a database up.
    /// Its calls have no deadline: the store does not use it.
    pub fn connect(&self) -> Result<postgres::Client, String> {
        let cfg = postgres::Config::from(self.settings()?);
        let r = if self.tls {
            cfg.connect(tokio_postgres_rustls::MakeRustlsConnect::new(
                (*Self::tls_config()).clone(),
            ))
        } else {
            cfg.connect(postgres::NoTls)
        };
        r.map_err(|e| {
            // The server's own message, without the connection string.
            let why = e.as_db_error().map_or("could not connect", |d| d.message());
            format!("postgres {}: {why}", self.describe())
        })
    }
}

/// Renders a configuration back to a URL (used to switch the database name).
fn render(c: &postgres::Config) -> String {
    let host = match c.get_hosts().first() {
        Some(postgres::config::Host::Tcp(h)) => h.clone(),
        #[cfg(unix)]
        Some(postgres::config::Host::Unix(p)) => {
            // A socket directory goes in the query string.
            return format!(
                "postgresql://{}@localhost/{}?host={}",
                uri_part(c.get_user().unwrap_or("postgres")),
                uri_part(c.get_dbname().unwrap_or("postgres")),
                uri_part(&p.display().to_string())
            );
        }
        None => "localhost".to_owned(),
    };
    let port = c.get_ports().first().copied().unwrap_or(5432);
    let auth = match c.get_password() {
        Some(p) => format!(
            "{}:{}@",
            uri_part(c.get_user().unwrap_or("postgres")),
            uri_part(&String::from_utf8_lossy(p))
        ),
        None => format!("{}@", uri_part(c.get_user().unwrap_or("postgres"))),
    };
    format!(
        "postgresql://{auth}{host}:{port}/{}",
        uri_part(c.get_dbname().unwrap_or("postgres"))
    )
}

fn uri_part(s: &str) -> String {
    crate::blob::sigv4::uri_encode(s, false)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn describe_never_shows_the_password() {
        let c = PostgresConfig::new(
            "postgresql://parla:s3cret@db.example.org:6543/org1",
            4,
            true,
        )
        .unwrap();
        assert_eq!(c.describe(), "db.example.org:6543/org1");
        assert!(!format!("{c:?}").contains("s3cret"));
        let other = c.with_database("org2").unwrap();
        assert_eq!(other.describe(), "db.example.org:6543/org2");
        assert!(format!("{other:?}").contains("org2"));
    }

    #[test]
    fn a_value_written_with_spaces_around_the_sign_is_kept() {
        let url = "host=db user=parla keepalives_idle = 5 keepalives_interval = 6 \
                   keepalives_retries = 7";
        let c = PostgresConfig::new(url, 1, false)
            .unwrap()
            .settings()
            .unwrap();
        assert_eq!(c.get_keepalives_idle(), Duration::from_secs(5));
        assert_eq!(c.get_keepalives_interval(), Some(Duration::from_secs(6)));
        assert_eq!(c.get_keepalives_retries(), Some(7));
    }

    #[test]
    fn rejects_garbage_without_echoing_it() {
        let e = PostgresConfig::new("not a url with s3cret", 4, true).unwrap_err();
        assert!(!e.contains("s3cret"));
        assert!(PostgresConfig::new("postgresql://h/db", 0, true).is_err());
    }
}
