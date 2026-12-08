//! The calls into IndexedDB: opening and upgrading, one future per request,
//! one future per cursor walk, one per transaction. Everything decided without
//! a browser is in the other modules; this file moves requests and results.

use std::any::Any;
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::future::Future;
use std::pin::Pin;
use std::rc::Rc;
use std::task::{Context, Poll};

use futures::channel::oneshot;
use store::StoreError;
use wasm_bindgen::prelude::*;
use web_sys::{
    DomException, Event, IdbCursor, IdbDatabase, IdbFactory, IdbObjectStore, IdbOpenDbRequest,
    IdbRequest, IdbTransaction, IdbTransactionMode, IdbVersionChangeEvent,
};

use crate::schema::{Step, Upgrade};

/// A browser error as a [`StoreError`], without the browser's message text (it
/// can quote keys and values). A full quota is [`StoreError::Limit`], so a
/// caller can fall back to another store; a database newer than this build is
/// a migration error.
pub fn map_js_error(e: &JsValue) -> StoreError {
    let name = e
        .dyn_ref::<DomException>()
        .map(DomException::name)
        .unwrap_or_default();
    map_name(&name)
}

/// What an open or a delete answers when another connection (another tab, or
/// a build that does not close on `versionchange`) keeps the database from
/// being upgraded or deleted. The request itself is cancelled where it can be.
pub const BLOCKED: &str = "indexeddb: blocked by another connection";

/// What an open answers when the browser offers no usable IndexedDB (storage
/// disabled, a private window that refuses it, a blocked origin).
pub const UNAVAILABLE: &str = "indexeddb: unavailable";

/// Whether `e` is the [`BLOCKED`] answer.
pub fn is_blocked(e: &StoreError) -> bool {
    matches!(e, StoreError::Other(m) if m == BLOCKED)
}

/// Whether `e` is the [`UNAVAILABLE`] answer.
pub fn is_unavailable(e: &StoreError) -> bool {
    matches!(e, StoreError::Other(m) if m == UNAVAILABLE)
}

/// [`map_js_error`] for the errors of opening or deleting: there, a state,
/// security or unknown error means the browser gives this page no IndexedDB
/// at all, not that a live connection closed.
pub fn map_open_js(e: &JsValue) -> StoreError {
    let name = e
        .dyn_ref::<DomException>()
        .map(DomException::name)
        .unwrap_or_default();
    map_open_name(&name)
}

fn map_open_name(name: &str) -> StoreError {
    match name {
        "InvalidStateError" | "SecurityError" | "UnknownError" => {
            StoreError::Other(UNAVAILABLE.to_string())
        }
        other => map_name(other),
    }
}

fn map_name(name: &str) -> StoreError {
    match name {
        "QuotaExceededError" => StoreError::Limit("browser storage quota exceeded"),
        "VersionError" => StoreError::Migration("database is newer than this build".to_string()),
        // The connection is closing or closed (the database was deleted or
        // upgraded by another tab).
        "InvalidStateError" => StoreError::Closed,
        "" => StoreError::Other("indexeddb: error".to_string()),
        other => StoreError::Other(format!("indexeddb: {other}")),
    }
}

fn error_of(req: &IdbRequest) -> StoreError {
    match req.error() {
        Ok(Some(e)) => map_name(&e.name()),
        _ => StoreError::Other("indexeddb: error".to_string()),
    }
}

type Sender<T> = Rc<RefCell<Option<oneshot::Sender<Result<T, StoreError>>>>>;

fn send<T>(tx: &Sender<T>, v: Result<T, StoreError>) {
    if let Some(s) = tx.borrow_mut().take() {
        let _ = s.send(v);
    }
}

/// The result of one request.
pub struct Req {
    rx: oneshot::Receiver<Result<JsValue, StoreError>>,
    req: IdbRequest,
    _ok: Closure<dyn FnMut(Event)>,
    _err: Closure<dyn FnMut(Event)>,
}

impl Future for Req {
    type Output = Result<JsValue, StoreError>;
    fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        Pin::new(&mut self.rx)
            .poll(cx)
            .map(|r| r.unwrap_or(Err(StoreError::Closed)))
    }
}

impl Drop for Req {
    fn drop(&mut self) {
        self.req.set_onsuccess(None);
        self.req.set_onerror(None);
    }
}

/// Waits for `req`. Call it right after issuing the request.
pub fn request(req: Result<IdbRequest, JsValue>) -> Result<Req, StoreError> {
    let req = req.map_err(|e| map_js_error(&e))?;
    let (s, rx) = oneshot::channel();
    let s: Sender<JsValue> = Rc::new(RefCell::new(Some(s)));
    let ok = {
        let (s, r) = (s.clone(), req.clone());
        Closure::<dyn FnMut(Event)>::new(move |_| {
            send(&s, r.result().map_err(|e| map_js_error(&e)))
        })
    };
    let err = {
        let (s, r) = (s.clone(), req.clone());
        Closure::<dyn FnMut(Event)>::new(move |_| send(&s, Err(error_of(&r))))
    };
    req.set_onsuccess(Some(ok.as_ref().unchecked_ref()));
    req.set_onerror(Some(err.as_ref().unchecked_ref()));
    Ok(Req {
        rx,
        req,
        _ok: ok,
        _err: err,
    })
}

/// What a cursor walk does with the row under the cursor.
pub enum Visit<T> {
    Item(T),
    Skip,
    Stop,
}

/// The rows of one cursor walk.
pub struct Scan<T> {
    rx: oneshot::Receiver<Result<Vec<T>, StoreError>>,
    req: IdbRequest,
    _ok: Closure<dyn FnMut(Event)>,
    _err: Closure<dyn FnMut(Event)>,
}

impl<T> Future for Scan<T> {
    type Output = Result<Vec<T>, StoreError>;
    fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        Pin::new(&mut self.rx)
            .poll(cx)
            .map(|r| r.unwrap_or(Err(StoreError::Closed)))
    }
}

impl<T> Drop for Scan<T> {
    fn drop(&mut self) {
        self.req.set_onsuccess(None);
        self.req.set_onerror(None);
    }
}

/// Walks the cursor `req` opened, one callback per row on a single handler (no
/// await per row), keeping the items `visit` returns until `limit` of them or
/// the end of the range. `visit` may stop early.
pub fn scan<T: 'static>(
    req: Result<IdbRequest, JsValue>,
    limit: usize,
    mut visit: impl FnMut(&IdbCursor) -> Result<Visit<T>, StoreError> + 'static,
) -> Result<Scan<T>, StoreError> {
    let req = req.map_err(|e| map_js_error(&e))?;
    let (s, rx) = oneshot::channel();
    let s: Sender<Vec<T>> = Rc::new(RefCell::new(Some(s)));
    let out: Rc<RefCell<Vec<T>>> = Rc::default();
    let ok = {
        let (s, r, out) = (s.clone(), req.clone(), out.clone());
        Closure::<dyn FnMut(Event)>::new(move |_| {
            let finish = |v: Result<(), StoreError>| {
                send(&s, v.map(|()| std::mem::take(&mut *out.borrow_mut())));
            };
            let cursor = match r.result() {
                Ok(c) if !c.is_null() && !c.is_undefined() => c.unchecked_into::<IdbCursor>(),
                Ok(_) => return finish(Ok(())),
                Err(e) => return finish(Err(map_js_error(&e))),
            };
            match visit(&cursor) {
                Ok(Visit::Item(t)) => {
                    out.borrow_mut().push(t);
                    if out.borrow().len() >= limit {
                        return finish(Ok(()));
                    }
                }
                Ok(Visit::Skip) => {}
                Ok(Visit::Stop) => return finish(Ok(())),
                Err(e) => return finish(Err(e)),
            }
            if let Err(e) = cursor.continue_() {
                finish(Err(map_js_error(&e)));
            }
        })
    };
    let err = {
        let (s, r) = (s.clone(), req.clone());
        Closure::<dyn FnMut(Event)>::new(move |_| send(&s, Err(error_of(&r))))
    };
    req.set_onsuccess(Some(ok.as_ref().unchecked_ref()));
    req.set_onerror(Some(err.as_ref().unchecked_ref()));
    Ok(Scan {
        rx,
        req,
        _ok: ok,
        _err: err,
    })
}

/// The transactions this page began on each database that have not ended yet,
/// and who waits for them. A connection that closes (dropped, or told by
/// another tab to) stays open for the browser until its transactions end, so
/// a delete issued meanwhile is answered `blocked` although it would go
/// through a moment later; [`delete`] waits for them first. An entry exists
/// only while a transaction runs.
#[derive(Default)]
struct Running {
    open: usize,
    waiters: Vec<oneshot::Sender<()>>,
}

thread_local! {
    static RUNNING: RefCell<HashMap<String, Running>> = RefCell::new(HashMap::new());
    /// The databases this page is deleting, by how many deletes: [`open`] of
    /// such a name waits for them to settle, so an open asked after a delete
    /// is never run in front of it (and wiped by it). An entry exists only
    /// while a delete is unsettled.
    static DELETING: RefCell<HashMap<String, Deleting>> = RefCell::new(HashMap::new());
}

#[derive(Default)]
struct Deleting {
    count: usize,
    waiters: Vec<oneshot::Sender<()>>,
}

fn running_begin(name: &str) {
    RUNNING.with(|r| {
        let mut r = r.borrow_mut();
        match r.get_mut(name) {
            Some(e) => e.open += 1,
            None => {
                r.insert(
                    name.to_string(),
                    Running {
                        open: 1,
                        waiters: Vec::new(),
                    },
                );
            }
        }
    });
}

fn running_end(name: &str) {
    let waiters = RUNNING.with(|r| {
        let mut r = r.borrow_mut();
        let Some(e) = r.get_mut(name) else {
            return Vec::new();
        };
        e.open = e.open.saturating_sub(1);
        if e.open > 0 {
            return Vec::new();
        }
        r.remove(name).map(|e| e.waiters).unwrap_or_default()
    });
    for w in waiters {
        let _ = w.send(());
    }
}

/// Resolves once no transaction this page began on `name` is running (at once
/// when none is). Unbounded while a live store on this page keeps starting
/// transactions on `name`: callers drop their stores first.
async fn transactions_ended(name: &str) {
    let rx = RUNNING.with(|r| {
        let mut r = r.borrow_mut();
        let e = r.get_mut(name)?;
        let (s, rx) = oneshot::channel();
        e.waiters.push(s);
        Some(rx)
    });
    if let Some(rx) = rx {
        let _ = rx.await;
    }
}

/// Counts `tx` as running until it completes or aborts, even when its [`Tx`]
/// is dropped first (the handlers of a `Tx` go with it). One self-freeing
/// listener serves both events (exactly one of them ends a transaction), and
/// `ended` keeps the count to one decrement however it ends.
fn track(tx: &IdbTransaction, name: String) {
    running_begin(&name);
    let ended = Rc::new(Cell::new(false));
    let f = {
        let (ended, name) = (ended.clone(), name.clone());
        Closure::once_into_js(move |_: Event| {
            if !ended.replace(true) {
                running_end(&name);
            }
        })
    };
    // A listener that cannot be added would leave the count up for good and a
    // delete waiting for it: count the transaction as ended at once.
    for ev in ["complete", "abort"] {
        if tx
            .add_event_listener_with_callback(ev, f.unchecked_ref())
            .is_err()
            && !ended.replace(true)
        {
            running_end(&name);
        }
    }
}

/// Marks `name` as being deleted until dropped (the delete settled, or its
/// future was dropped).
struct DeleteMark(String);

impl DeleteMark {
    fn new(name: &str) -> Self {
        DELETING.with(|d| {
            let mut d = d.borrow_mut();
            match d.get_mut(name) {
                Some(e) => e.count += 1,
                None => {
                    d.insert(
                        name.to_string(),
                        Deleting {
                            count: 1,
                            waiters: Vec::new(),
                        },
                    );
                }
            }
        });
        Self(name.to_string())
    }
}

impl Drop for DeleteMark {
    fn drop(&mut self) {
        let waiters = DELETING.with(|d| {
            let mut d = d.borrow_mut();
            let Some(e) = d.get_mut(&self.0) else {
                return Vec::new();
            };
            e.count = e.count.saturating_sub(1);
            if e.count > 0 {
                return Vec::new();
            }
            d.remove(&self.0).map(|e| e.waiters).unwrap_or_default()
        });
        for w in waiters {
            let _ = w.send(());
        }
    }
}

/// Resolves once no delete of `name` is pending (at once when none is).
async fn deletes_settled(name: &str) {
    loop {
        let rx = DELETING.with(|d| {
            let mut d = d.borrow_mut();
            let e = d.get_mut(name)?;
            let (s, rx) = oneshot::channel();
            e.waiters.push(s);
            Some(rx)
        });
        match rx {
            // A delete asked meanwhile is waited for too.
            Some(rx) => {
                let _ = rx.await;
            }
            None => return,
        }
    }
}

/// A transaction and the future of its end. Dropping it before
/// [`finish`](Tx::finish) aborts the transaction (nothing it wrote is kept)
/// and unhooks its handlers, so a half-run operation never half-commits.
pub struct Tx {
    pub tx: IdbTransaction,
    rx: oneshot::Receiver<Result<(), StoreError>>,
    done: bool,
    _complete: Closure<dyn FnMut(Event)>,
    _abort: Closure<dyn FnMut(Event)>,
}

impl Tx {
    pub fn store(&self, name: &str) -> Result<IdbObjectStore, StoreError> {
        self.tx.object_store(name).map_err(|e| map_js_error(&e))
    }

    /// Resolves when the transaction has committed (or failed). Await it last:
    /// a write is durable only then.
    pub async fn finish(mut self) -> Result<(), StoreError> {
        let r = (&mut self.rx).await.unwrap_or(Err(StoreError::Closed));
        self.done = true;
        r
    }
}

impl Drop for Tx {
    fn drop(&mut self) {
        if !self.done {
            // Fails when the transaction is already finishing; then it ends by
            // itself and there is nothing to undo.
            let _ = self.tx.abort();
        }
        // The events of an abort arrive later: they must find no handler (the
        // closures go with this value).
        self.tx.set_oncomplete(None);
        self.tx.set_onabort(None);
    }
}

/// Opens one transaction over `stores`.
pub fn begin(db: &IdbDatabase, stores: &[&str], write: bool) -> Result<Tx, StoreError> {
    let names: js_sys::Array = stores.iter().map(|s| JsValue::from_str(s)).collect();
    let mode = if write {
        IdbTransactionMode::Readwrite
    } else {
        IdbTransactionMode::Readonly
    };
    let tx = db
        .transaction_with_str_sequence_and_mode(&names, mode)
        .map_err(|e| map_js_error(&e))?;
    track(&tx, db.name());
    let (s, rx) = oneshot::channel();
    let s: Sender<()> = Rc::new(RefCell::new(Some(s)));
    let complete = {
        let s = s.clone();
        Closure::<dyn FnMut(Event)>::new(move |_| send(&s, Ok(())))
    };
    let abort = {
        let (s, tx) = (s.clone(), tx.clone());
        Closure::<dyn FnMut(Event)>::new(move |_| {
            let e = match tx.error() {
                Some(e) => map_name(&e.name()),
                // Aborted without an error: by the code that began it.
                None => StoreError::Other("indexeddb: aborted".to_string()),
            };
            send(&s, Err(e));
        })
    };
    tx.set_oncomplete(Some(complete.as_ref().unchecked_ref()));
    tx.set_onabort(Some(abort.as_ref().unchecked_ref()));
    Ok(Tx {
        tx,
        rx,
        done: false,
        _complete: complete,
        _abort: abort,
    })
}

pub fn factory() -> Result<IdbFactory, StoreError> {
    js_sys::Reflect::get(&js_sys::global(), &JsValue::from_str("indexedDB"))
        .ok()
        .and_then(|f| f.dyn_into::<IdbFactory>().ok())
        .ok_or_else(|| StoreError::Other(UNAVAILABLE.to_string()))
}

/// An open connection. Dropping it closes it.
pub struct Conn {
    pub db: IdbDatabase,
    _on_change: Closure<dyn FnMut(Event)>,
}

impl Drop for Conn {
    fn drop(&mut self) {
        self.db.set_onversionchange(None);
        self.db.close();
    }
}

/// Where an abandoned request's closures wait for its last event: they cannot
/// go with the caller (its events still arrive), and the terminal event takes
/// them out and drops them, so a request never keeps a handler for good.
type Parked = Rc<RefCell<Option<Vec<Box<dyn Any>>>>>;

/// The shared state of one open or delete request's handlers.
#[derive(Clone, Default)]
struct Life {
    parked: Parked,
    /// Its terminal event (success or error) has arrived.
    ended: Rc<Cell<bool>>,
}

impl Life {
    /// Called by a terminal event handler: the request is over, so unhook it
    /// and drop the parked closures once the running handler has returned
    /// (a closure is not dropped while it runs).
    fn end(&self, req: &IdbOpenDbRequest) {
        self.ended.set(true);
        req.set_onsuccess(None);
        req.set_onerror(None);
        req.set_onblocked(None);
        req.set_onupgradeneeded(None);
        if let Some(h) = self.parked.borrow_mut().take() {
            wasm_bindgen_futures::spawn_local(async move { drop(h) });
        }
    }
}

/// The handlers of one open or delete request. They are released once the
/// request has settled; a request that is abandoned (blocked, or the caller
/// went away) leaves them parked until its terminal event.
struct Handlers {
    req: IdbOpenDbRequest,
    keep: Vec<Box<dyn Any>>,
    settled: bool,
    life: Life,
    abandoned: Rc<Cell<bool>>,
}

impl Drop for Handlers {
    fn drop(&mut self) {
        if self.settled || self.life.ended.get() {
            self.req.set_onsuccess(None);
            self.req.set_onerror(None);
            self.req.set_onblocked(None);
            self.req.set_onupgradeneeded(None);
        } else {
            // The caller is gone (or the request is blocked) and the request is
            // still live: whatever it yields late is undone, and its closures
            // stay until its last event.
            self.abandoned.set(true);
            *self.life.parked.borrow_mut() = Some(std::mem::take(&mut self.keep));
        }
    }
}

// Test seam: how many open or delete requests still hold their handlers.
#[cfg(feature = "test-support")]
thread_local! {
    static LIVE: Cell<usize> = const { Cell::new(0) };
}

/// Test seam: counts a request whose handlers are alive until it is dropped.
#[cfg(feature = "test-support")]
struct Live;

#[cfg(feature = "test-support")]
impl Live {
    fn new() -> Self {
        LIVE.with(|c| c.set(c.get() + 1));
        Live
    }
}

#[cfg(feature = "test-support")]
impl Drop for Live {
    fn drop(&mut self) {
        LIVE.with(|c| c.set(c.get() - 1));
    }
}

/// Test seam: the transactions this page began on `name` that have not ended.
#[cfg(feature = "test-support")]
pub fn running_transactions(name: &str) -> usize {
    RUNNING.with(|r| r.borrow().get(name).map_or(0, |e| e.open))
}

/// Test seam: the open or delete requests that still hold their handlers (a
/// settled request holds none; a blocked one holds them until its own end).
#[cfg(feature = "test-support")]
pub fn live_request_handlers() -> usize {
    LIVE.with(Cell::get)
}

/// Waits for an open or delete request: its result, its error, or the answer
/// that another connection blocks it ([`BLOCKED`], and `abandoned` is set so a
/// late success is undone: a late open closes its connection and a late
/// upgrade aborts).
async fn settle(
    req: &IdbOpenDbRequest,
    abandoned: &Rc<Cell<bool>>,
    mut keep: Vec<Box<dyn Any>>,
) -> Result<JsValue, StoreError> {
    let (s, rx) = oneshot::channel();
    let s: Sender<JsValue> = Rc::new(RefCell::new(Some(s)));
    let life = Life::default();
    let ok = {
        let (s, r, ab, life) = (s.clone(), req.clone(), abandoned.clone(), life.clone());
        Closure::<dyn FnMut(Event)>::new(move |_| {
            let result = r.result().map_err(|e| map_open_js(&e));
            if ab.get() {
                if let Some(db) = result.ok().and_then(|d| d.dyn_into::<IdbDatabase>().ok()) {
                    db.close();
                }
            } else {
                send(&s, result);
            }
            life.end(&r);
        })
    };
    let err = {
        let (s, r, life) = (s.clone(), req.clone(), life.clone());
        Closure::<dyn FnMut(Event)>::new(move |_| {
            let e = match r.error() {
                Ok(Some(e)) => map_open_name(&e.name()),
                _ => StoreError::Other("indexeddb: error".to_string()),
            };
            send(&s, Err(e));
            life.end(&r);
        })
    };
    let blocked = {
        let (s, ab) = (s.clone(), abandoned.clone());
        Closure::<dyn FnMut(Event)>::new(move |_| {
            ab.set(true);
            send(&s, Err(StoreError::Other(BLOCKED.to_string())));
        })
    };
    req.set_onsuccess(Some(ok.as_ref().unchecked_ref()));
    req.set_onerror(Some(err.as_ref().unchecked_ref()));
    req.set_onblocked(Some(blocked.as_ref().unchecked_ref()));
    keep.extend([
        Box::new(ok) as Box<dyn Any>,
        Box::new(err),
        Box::new(blocked),
    ]);
    #[cfg(feature = "test-support")]
    keep.push(Box::new(Live::new()));
    let mut handlers = Handlers {
        req: req.clone(),
        keep,
        settled: false,
        life,
        abandoned: abandoned.clone(),
    };
    let r = rx.await.unwrap_or(Err(StoreError::Closed));
    handlers.settled = !matches!(&r, Err(e) if is_blocked(e));
    r
}

/// Opens `name` at the version of `steps`, running the steps from the stored
/// version on when it is older. A database newer than `steps` is refused; one
/// that another connection keeps from upgrading answers [`BLOCKED`] (the
/// upgrade is then cancelled); no IndexedDB at all answers [`UNAVAILABLE`]. A
/// step that fails aborts the upgrade, so the database stays as it was. If the
/// caller drops the future before it settles, a connection that opens late is
/// closed and a late upgrade is aborted.
pub async fn open(name: &str, steps: &'static [Step]) -> Result<Conn, StoreError> {
    let version =
        u32::try_from(steps.len()).map_err(|_| StoreError::Other("too many steps".into()))?;
    // After a delete of this name asked before: not in front of it.
    deletes_settled(name).await;
    let open: IdbOpenDbRequest = factory()?
        .open_with_u32(name, version)
        .map_err(|e| map_open_js(&e))?;
    let failed: Rc<RefCell<Option<StoreError>>> = Rc::default();
    let abandoned: Rc<Cell<bool>> = Rc::default();
    let upgrade = {
        let (open, failed, abandoned) = (open.clone(), failed.clone(), abandoned.clone());
        let name = name.to_string();
        Closure::<dyn FnMut(IdbVersionChangeEvent)>::new(move |ev: IdbVersionChangeEvent| {
            let tx = open.transaction();
            let db = open
                .result()
                .ok()
                .and_then(|d| d.dyn_into::<IdbDatabase>().ok());
            // Aborting the upgrade leaves the database as it was; never commit
            // an upgrade that cannot run its steps.
            let abort = |e: StoreError| {
                *failed.borrow_mut() = Some(e);
                match (&tx, &db) {
                    (Some(tx), _) => {
                        let _ = tx.abort();
                    }
                    (None, Some(db)) => db.close(),
                    (None, None) => {}
                }
            };
            if abandoned.get() {
                return abort(StoreError::Other(BLOCKED.to_string()));
            }
            let (Some(db), Some(tx)) = (&db, &tx) else {
                // A browser always hands the upgrade its transaction, so this
                // does not happen. Without it nothing can be aborted and the
                // version bump would stay with no stores behind it: a database
                // that was just created (version 0) holds nothing, so it is
                // deleted; an existing one is only closed, and keeps the bumped
                // version.
                let fresh = ev.old_version() < 1.0;
                abort(StoreError::Other(
                    "indexeddb: upgrade without a transaction".to_string(),
                ));
                if fresh {
                    let name = name.clone();
                    wasm_bindgen_futures::spawn_local(async move {
                        let _ = delete(&name).await;
                    });
                }
                return;
            };
            let from = ev.old_version() as usize;
            let up = Upgrade { db, tx };
            for step in &steps[from.min(steps.len())..] {
                if let Err(e) = step(&up) {
                    return abort(e);
                }
            }
        })
    };
    open.set_onupgradeneeded(Some(upgrade.as_ref().unchecked_ref()));
    let result = settle(&open, &abandoned, vec![Box::new(upgrade)]).await;
    let db = match result {
        Ok(db) => db.unchecked_into::<IdbDatabase>(),
        Err(e) => {
            let e = if is_blocked(&e) {
                e
            } else {
                failed.borrow_mut().take().unwrap_or(e)
            };
            return Err(e);
        }
    };
    if let Some(e) = failed.borrow_mut().take() {
        db.close();
        return Err(e);
    }
    // Another tab upgrading or deleting the database must not wait for this
    // connection: close it; later operations answer `Closed`.
    let d = db.clone();
    let on_change = Closure::<dyn FnMut(Event)>::new(move |_| d.close());
    db.set_onversionchange(Some(on_change.as_ref().unchecked_ref()));
    Ok(Conn {
        db,
        _on_change: on_change,
    })
}

/// Deletes the database `name`, waiting for the other connections to close.
/// A connection that does not close answers [`BLOCKED`] (the deletion stays
/// requested and completes when that connection closes; a second tab that is
/// mid-transaction can still give a transient `blocked`). The transactions this
/// page still has running on `name` (an operation of a dropped store that has
/// not ended) are waited for first: a connection closes only after them, the
/// browser reports `blocked` while they run, and a request cannot be asked
/// again to get a fresh answer (it queues behind the blocked one). That wait
/// is unbounded while a live store on this page keeps starting transactions on
/// `name`, so drop the stores first. An [`open`] of `name` asked after this
/// call waits until the delete has settled.
pub async fn delete(name: &str) -> Result<(), StoreError> {
    delete_marked(name, DeleteMark::new(name)).await
}

/// [`delete`] for a caller that must mark the delete before its first poll
/// (`spawn_local` runs it later, and an open asked meanwhile must wait).
pub fn delete_detached(name: &str, on_error: impl FnOnce(StoreError) + 'static) {
    let mark = DeleteMark::new(name);
    let name = name.to_string();
    wasm_bindgen_futures::spawn_local(async move {
        if let Err(e) = delete_marked(&name, mark).await {
            on_error(e);
        }
    });
}

async fn delete_marked(name: &str, _mark: DeleteMark) -> Result<(), StoreError> {
    transactions_ended(name).await;
    let req = factory()?
        .delete_database(name)
        .map_err(|e| map_open_js(&e))?;
    settle(&req, &Rc::default(), Vec::new()).await.map(drop)
}
