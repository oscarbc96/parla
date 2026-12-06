//! `Send` where it is real, and not where the browser has one thread.
//!
//! `domain::ChatProvider` hands out `Send` futures. On wasm32-unknown-unknown
//! the futures of `fetch` and `WebSocket` hold JavaScript values, which are
//! not `Send`, and nothing ever moves between threads: the wasm module runs on
//! one. [`sendable`] is the identity on desktop (the bound stays checked) and a
//! `SendWrapper` in the browser (a panic if it were ever polled on another
//! thread, which cannot happen there).

use std::future::Future;

/// `Send` on desktop, nothing in the browser.
#[cfg(not(target_arch = "wasm32"))]
pub trait MaybeSend: Send {}
#[cfg(not(target_arch = "wasm32"))]
impl<T: Send + ?Sized> MaybeSend for T {}

/// `Send` on desktop, nothing in the browser.
#[cfg(target_arch = "wasm32")]
pub trait MaybeSend {}
#[cfg(target_arch = "wasm32")]
impl<T: ?Sized> MaybeSend for T {}

/// `f`, as a `Send` future.
#[cfg(not(target_arch = "wasm32"))]
pub fn sendable<F: Future + Send>(f: F) -> F {
    f
}

/// `f`, as a `Send` future.
#[cfg(target_arch = "wasm32")]
pub fn sendable<F: Future>(f: F) -> impl Future<Output = F::Output> + Send {
    send_wrapper::SendWrapper::new(f)
}
