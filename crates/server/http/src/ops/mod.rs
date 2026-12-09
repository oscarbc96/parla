//! Operations: structured logs, metrics, health and readiness,
//! request ids, and the drain state used by graceful shutdown.

pub mod http;
pub mod log;
pub mod metrics;

use std::net::SocketAddr;
use std::sync::atomic::{AtomicBool, Ordering};

pub use log::{Level, Logger};
pub use metrics::Metrics;

/// Settings of the operational surface.
#[derive(Clone, Debug)]
pub struct OpsConfig {
    /// Log lines as JSON objects instead of `key=value` text.
    pub log_json: bool,
    pub log_level: Level,
    /// When set, `/metrics` on the main listener needs this bearer token.
    pub metrics_token: Option<String>,
    /// When set, the binary also serves `/metrics` and `/healthz` here, with
    /// no token unless `metrics_token` is set too.
    pub metrics_listen: Option<SocketAddr>,
    /// How long shutdown waits for in-flight requests and sockets.
    pub drain_seconds: u64,
}

impl Default for OpsConfig {
    fn default() -> Self {
        Self {
            log_json: false,
            log_level: Level::Info,
            metrics_token: None,
            metrics_listen: None,
            drain_seconds: 20,
        }
    }
}

pub struct Ops {
    pub cfg: OpsConfig,
    pub log: Logger,
    pub metrics: Metrics,
    draining: AtomicBool,
}

impl Ops {
    pub fn new(cfg: &OpsConfig) -> Self {
        Self {
            cfg: cfg.clone(),
            log: Logger::new(cfg.log_json, cfg.log_level),
            metrics: Metrics::default(),
            draining: AtomicBool::new(false),
        }
    }

    /// Marks the server as draining: `/readyz` answers `503`.
    pub fn begin_drain(&self) {
        self.draining.store(true, Ordering::Release);
    }

    pub fn is_draining(&self) -> bool {
        self.draining.load(Ordering::Acquire)
    }
}

/// Routes the sign-in security log into the structured log and the metrics.
/// The auth module writes `security event=NAME key=value ...` lines of ids;
/// they come out as one record each with the same fields.
pub fn attach_security_log(ops: &std::sync::Arc<Ops>, auth: &crate::auth::Auth) {
    attach_security_log_observed(ops, auth, std::sync::Arc::new(vec![]));
}

/// [`attach_security_log`], also telling `observers` of every entry.
pub fn attach_security_log_observed(
    ops: &std::sync::Arc<Ops>,
    auth: &crate::auth::Auth,
    observers: std::sync::Arc<Vec<std::sync::Arc<dyn parla_server_ext::EventObserver>>>,
) {
    let ops = ops.clone();
    auth.set_log_sink(move |line| {
        let rest = line.strip_prefix("security ").unwrap_or(line);
        let mut event = "";
        let mut fields: Vec<(&str, &str)> = vec![];
        for part in rest.split(' ') {
            match part.split_once('=') {
                Some(("event", v)) => event = v,
                Some((k, v)) => fields.push((k, v)),
                None => {}
            }
        }
        ops.metrics.security_event(event);
        for o in observers.iter() {
            o.security(event, &fields);
        }
        fields.insert(0, ("event", event));
        ops.log.log(Level::Info, "security", &fields, &[]);
    });
}
