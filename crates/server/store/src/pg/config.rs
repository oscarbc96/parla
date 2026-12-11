//! Settings of the storage engine: SQLite (the default) or PostgreSQL.
//! The server always uses the in-process event bus; two server processes on one
//! database are not supported.

use std::str::FromStr;
use std::sync::Arc;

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

    /// A blocking connection.
    pub fn connect(&self) -> Result<postgres::Client, String> {
        let cfg = postgres::Config::from_str(&self.url).map_err(|_| "bad url".to_owned())?;
        let r = if self.tls {
            cfg.connect(tokio_postgres_rustls::MakeRustlsConnect::new(
                (*Self::tls_config()).clone(),
            ))
        } else {
            cfg.connect(postgres::NoTls)
        };
        r.map_err(|e| format!("postgres {}: {}", self.describe(), db_message(&e)))
    }
}

/// The server's own message, without the connection string.
pub(crate) fn db_message(e: &postgres::Error) -> String {
    e.as_db_error()
        .map(|d| d.message().to_owned())
        .unwrap_or_else(|| "could not connect".to_owned())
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
    fn rejects_garbage_without_echoing_it() {
        let e = PostgresConfig::new("not a url with s3cret", 4, true).unwrap_err();
        assert!(!e.contains("s3cret"));
        assert!(PostgresConfig::new("postgresql://h/db", 0, true).is_err());
    }
}
