//! What one instantiated plugin may do: its id, the manifest it shipped, the
//! grant the user accepted, the app backend and the per-instance HTTP and
//! `exec` limits.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock, PoisonError};
use std::time::{Duration, Instant};

use crate::backend::{ApiError, HostBackend, RefusingBackend};
use crate::caps::Grant;
use crate::manifest::{Manifest, ManifestSource, PluginId, parse};

/// Requests one instance may have in flight.
pub const HTTP_CONCURRENT: usize = 4;
/// Requests one instance may make per minute.
pub const HTTP_PER_MINUTE: u32 = 120;
/// Programs one instance may have running.
pub const EXEC_CONCURRENT: usize = 2;
/// Programs one instance may run per minute.
pub const EXEC_PER_MINUTE: u32 = 30;
/// Most `exec` runs of a `write` shape a minute, per instance; they count
/// against [`EXEC_PER_MINUTE`] too.
pub const EXEC_WRITES_PER_MINUTE: u32 = 6;
/// The window the per-minute limits count over.
const WINDOW: Duration = Duration::from_secs(60);

/// Everything a host call of one instance needs besides the call itself.
/// One context goes to one instance; a clone shares its limiters.
#[derive(Clone)]
pub struct PluginContext {
    /// The plugin's id: namespaces secrets and names the `User-Agent`.
    pub id: PluginId,
    /// The grant checked on every host call.
    pub grant: Arc<Grant>,
    /// The manifest, for declared settings and the memory cap.
    pub manifest: Arc<Manifest>,
    /// The app side of the host API.
    pub backend: Arc<dyn HostBackend>,
    /// `[limits] memory_mb`; `None` is the default 16 MiB.
    pub memory_mb: Option<u32>,
    pub(crate) http: Arc<Limiter>,
    pub(crate) exec: Arc<Limiter>,
    pub(crate) exec_writes: Arc<Limiter>,
}

impl PluginContext {
    /// A context for `manifest`'s plugin with the user's `grant`.
    pub fn new(
        id: PluginId,
        manifest: Arc<Manifest>,
        grant: Arc<Grant>,
        backend: Arc<dyn HostBackend>,
    ) -> Self {
        Self {
            id,
            memory_mb: Some(manifest.limits.memory_mb),
            manifest,
            grant,
            backend,
            http: Arc::new(Limiter::http()),
            exec: Arc::new(Limiter::exec()),
            exec_writes: Arc::new(Limiter::exec_writes()),
        }
    }

    /// A context with `memory_mb`, an empty grant and a backend that refuses
    /// everything: what [`PluginEngine::instantiate`](crate::engine::PluginEngine::instantiate)
    /// gives an instance made without the app.
    pub fn with_memory(memory_mb: Option<u32>) -> Self {
        Self {
            memory_mb,
            ..Self::default()
        }
    }
}

impl Default for PluginContext {
    fn default() -> Self {
        Self {
            id: plugin_host_id(),
            grant: Arc::new(Grant::default()),
            manifest: default_manifest(),
            backend: Arc::new(RefusingBackend),
            memory_mb: None,
            http: Arc::new(Limiter::http()),
            exec: Arc::new(Limiter::exec()),
            exec_writes: Arc::new(Limiter::exec_writes()),
        }
    }
}

/// The id the host's own test instances carry.
const HOST_ID: &str = "plugin-host";

fn plugin_host_id() -> PluginId {
    PluginId::parse(HOST_ID).expect("valid plugin id")
}

/// The empty manifest an instance without a plugin uses.
fn default_manifest() -> Arc<Manifest> {
    static MANIFEST: OnceLock<Manifest> = OnceLock::new();
    let manifest = MANIFEST.get_or_init(|| {
        parse(
            "id = \"plugin-host\"\nname = \"Plugin host\"\nversion = \"0.0.0\"\napi = \"0.1\"\n",
            ManifestSource::Package,
        )
        .expect("the host's own manifest is valid")
    });
    Arc::new(manifest.clone())
}

/// One instance's concurrency and rate counters for one kind of call (HTTP
/// requests, or programs run through `exec`). Bounded: a counter and one
/// window, reset in place.
pub(crate) struct Limiter {
    concurrent: AtomicUsize,
    window: Mutex<Window>,
    max_concurrent: usize,
    per_minute: u32,
    /// What `error.limit` names.
    what: &'static str,
}

struct Window {
    start: Instant,
    used: u32,
}

impl Limiter {
    fn new(max_concurrent: usize, per_minute: u32, what: &'static str) -> Self {
        Self {
            concurrent: AtomicUsize::new(0),
            window: Mutex::new(Window {
                start: Instant::now(),
                used: 0,
            }),
            max_concurrent,
            per_minute,
            what,
        }
    }

    /// [`HTTP_CONCURRENT`] in flight, [`HTTP_PER_MINUTE`] a minute.
    pub(crate) fn http() -> Self {
        Self::new(HTTP_CONCURRENT, HTTP_PER_MINUTE, "http rate")
    }

    /// [`EXEC_CONCURRENT`] running, [`EXEC_PER_MINUTE`] a minute.
    pub(crate) fn exec() -> Self {
        Self::new(EXEC_CONCURRENT, EXEC_PER_MINUTE, "exec rate")
    }

    /// [`EXEC_WRITES_PER_MINUTE`] a minute; the concurrent slots are the
    /// ones of [`Limiter::exec`].
    pub(crate) fn exec_writes() -> Self {
        Self::new(EXEC_CONCURRENT, EXEC_WRITES_PER_MINUTE, "exec rate")
    }

    fn over(&self) -> ApiError {
        ApiError::Limit(self.what.to_owned())
    }

    /// Reserves one of the concurrent slots until the permit drops.
    pub(crate) fn permit(self: &Arc<Self>) -> Result<Permit, ApiError> {
        let now = self.concurrent.fetch_add(1, Ordering::SeqCst) + 1;
        if now > self.max_concurrent {
            self.concurrent.fetch_sub(1, Ordering::SeqCst);
            return Err(self.over());
        }
        Ok(Permit {
            limiter: self.clone(),
        })
    }

    /// Counts one call against the per-minute limit.
    pub(crate) fn count(&self) -> Result<(), ApiError> {
        let mut window = self.window.lock().unwrap_or_else(PoisonError::into_inner);
        if window.start.elapsed() >= WINDOW {
            window.start = Instant::now();
            window.used = 0;
        }
        if window.used >= self.per_minute {
            return Err(self.over());
        }
        window.used += 1;
        Ok(())
    }
}

/// One in-flight slot; dropping it frees it.
pub(crate) struct Permit {
    limiter: Arc<Limiter>,
}

impl Drop for Permit {
    fn drop(&mut self) {
        self.limiter.concurrent.fetch_sub(1, Ordering::SeqCst);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn four_requests_at_a_time() {
        let limiter = Arc::new(Limiter::http());
        let permits: Vec<Permit> = (0..HTTP_CONCURRENT)
            .map(|_| limiter.permit().unwrap())
            .collect();
        let err = match limiter.permit() {
            Ok(_) => panic!("a fifth slot"),
            Err(e) => e,
        };
        assert_eq!(err, ApiError::Limit("http rate".into()));
        drop(permits);
        assert!(limiter.permit().is_ok());
    }

    #[test]
    fn a_hundred_and_twenty_a_minute() {
        let limiter = Limiter::http();
        for _ in 0..HTTP_PER_MINUTE {
            limiter.count().unwrap();
        }
        assert_eq!(
            limiter.count().unwrap_err(),
            ApiError::Limit("http rate".into())
        );
    }

    #[test]
    fn two_programs_at_a_time() {
        let limiter = Arc::new(Limiter::exec());
        let permits: Vec<Permit> = (0..EXEC_CONCURRENT)
            .map(|_| limiter.permit().unwrap())
            .collect();
        let err = match limiter.permit() {
            Ok(_) => panic!("a third slot"),
            Err(e) => e,
        };
        assert_eq!(err, ApiError::Limit("exec rate".into()));
        drop(permits);
        assert!(limiter.permit().is_ok());
    }

    #[test]
    fn thirty_programs_a_minute() {
        let limiter = Limiter::exec();
        for _ in 0..EXEC_PER_MINUTE {
            limiter.count().unwrap();
        }
        assert_eq!(
            limiter.count().unwrap_err(),
            ApiError::Limit("exec rate".into())
        );
    }
}
