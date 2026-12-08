//! Where the browser app keeps messages between visits: the choice between the
//! browser's own database and memory, how long it waits for the browser, how
//! old a kept message may get, and the database's name. The browser calls
//! (open, delete, the timer) are injected from `boot`; this part has none, so
//! the host tests cover it.

use std::future::Future;
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use domain::MessageTs;
use futures::future::{Either, select};
use settings::WorkspaceKey;
use store::{MemoryStore, Store, StoreError};

/// How long the browser has to open the database before the app starts on
/// memory. A one-shot: an open that has not answered by then is a browser that
/// is stuck (a blocked upgrade, a hung profile), not one that is slow.
pub const OPEN_TIMEOUT: Duration = Duration::from_secs(5);

/// Messages older than this are dropped from the device copy when it is
/// opened (once per visit, no timer). Drafts and the unsent outbox are kept.
pub const RETENTION_SECS: u64 = 30 * 86_400;

/// Removes the database of that name (the browser's delete, injected by
/// `boot`). Owned by the root, which asks it when a session ends, so it needs
/// no open store.
pub type Eraser = Rc<dyn Fn(&str)>;

/// Where the session's store lives.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kept {
    /// The browser's database: what is stored outlives the tab.
    Device,
    /// Memory: nothing outlives the tab (storage the browser refuses, as a
    /// private window does).
    Memory,
}

/// The store the session uses, given the answer of opening the device
/// database. Any failure falls back to memory: the app starts either way, and
/// a cache that cannot be kept is not a reason to stop. `expected` says
/// whether the failure is one the browser is known to give (storage
/// unavailable or blocked): it is logged quietly, any other one as a warning.
pub fn choose(
    opened: Result<Arc<dyn Store>, StoreError>,
    expected: impl Fn(&StoreError) -> bool,
) -> (Arc<dyn Store>, Kept) {
    match opened {
        Ok(store) => (store, Kept::Device),
        Err(e) => {
            if expected(&e) {
                log::debug!("messages are not kept on this device: {e}");
            } else {
                log::warn!("could not open the device store: {e}");
            }
            (Arc::new(MemoryStore::default()), Kept::Memory)
        }
    }
}

/// The oldest timestamp a kept message may have at `now_secs` (Unix seconds).
pub fn retention_cutoff(now_secs: u64) -> MessageTs {
    MessageTs(Arc::from(format!(
        "{}.000000",
        now_secs.saturating_sub(RETENTION_SECS)
    )))
}

/// Opens the device store through `opener`, within `timeout`; whatever else
/// happens (an error, a timeout) the app starts on memory. `expected` says
/// whether an error is one the browser is known to give (see [`choose`]). Only
/// the open is raced against the timer: the prune ([`prune_old`]) runs after,
/// detached, so a slow one never costs the copy.
pub async fn open_store(
    opener: impl Future<Output = Result<Arc<dyn Store>, StoreError>>,
    timeout: impl Future<Output = ()>,
    expected: impl Fn(&StoreError) -> bool,
) -> (Arc<dyn Store>, Kept) {
    futures::pin_mut!(opener, timeout);
    let opened = match select(opener, timeout).await {
        Either::Left((r, _)) => r,
        Either::Right(_) => Err(StoreError::Other("device store: open timed out".into())),
    };
    choose(opened, expected)
}

/// Drops the messages past the retention from an opened store, once per visit.
/// A failed prune is logged and the store is kept: it only costs space. The
/// prune writes no gap marker, so it leaves no trace of what it removed.
pub async fn prune_old(store: Arc<dyn Store>, ws: WorkspaceKey, now_secs: u64) {
    if let Err(e) = store.prune_messages(&ws, &retention_cutoff(now_secs)).await {
        log::warn!("could not drop old messages from the device store: {e}");
    }
}

/// One length-prefixed part of a database name: the length is read first, so
/// no value, whatever it holds, can run into its neighbour.
fn part(out: &mut String, v: &str) {
    out.push(':');
    out.push_str(&v.len().to_string());
    out.push(':');
    out.push_str(v);
}

/// The name of the database of one account on one server: the workspace, the
/// server address and the signed-in user, each length-prefixed. Two accounts,
/// or two servers that return the same workspace id, never share one, and
/// signing out of one removes exactly its own.
pub fn database_name(ws: &WorkspaceKey, server: &str, user: &str) -> String {
    let mut name = String::from("parla");
    for v in [&*ws.provider.0, &*ws.id.0, server, user] {
        part(&mut name, v);
    }
    name
}

/// The database of `ws` as its account row names it; `None` when the tab holds
/// no row for it (nothing to open, nothing to erase).
pub fn database_for(accounts: &[native_web::WebAccount], ws: &WorkspaceKey) -> Option<String> {
    let a = accounts.iter().find(|a| a.workspace == *ws.id.0)?;
    Some(database_name(ws, &a.address, &a.user_id))
}

/// The database a sign-in left behind: the account row of `ws` before it
/// (`before`) named one, and the row after it (`after`) names another (another
/// user or server on the same workspace replaced the row). `None` when the row
/// is the same, or there was none.
pub fn replaced_database(
    before: &[native_web::WebAccount],
    after: &[native_web::WebAccount],
    ws: &WorkspaceKey,
) -> Option<String> {
    let old = database_for(before, ws)?;
    (database_for(after, ws).as_deref() != Some(&old)).then_some(old)
}
