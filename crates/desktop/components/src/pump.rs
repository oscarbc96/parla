//! Driving a provider task and its progress stream together.

use std::cell::RefCell;
use std::rc::Rc;

use futures::channel::mpsc::UnboundedReceiver;
use futures::{Stream, StreamExt as _};
use gpui::{Context, Task};

/// The steps of a run, shared by the task that applies them and the view, which
/// takes the last ones when it ends.
pub(crate) struct Steps<T>(Rc<RefCell<UnboundedReceiver<T>>>);

impl<T: 'static> Steps<T> {
    pub(crate) fn new(rx: UnboundedReceiver<T>) -> Self {
        Self(Rc::new(RefCell::new(rx)))
    }

    pub(crate) fn stream(&self) -> impl Stream<Item = T> + Unpin + use<T> {
        let rx = self.0.clone();
        futures::stream::poll_fn(move |cx| rx.borrow_mut().poll_next_unpin(cx))
    }

    /// Ends the run's reports: the steps already sent, and later ones are refused.
    pub(crate) fn stop(&self) -> Vec<T> {
        sign_in_api::stop_steps(&mut self.0.borrow_mut())
    }
}

/// Runs `task` while reporting every step of `rx` to `step`, then `done` with
/// the task's result (after any steps still queued). Dropping the returned
/// task drops both, cancelling the work.
pub(crate) fn pump<V, T, R>(
    task: Task<R>,
    rx: impl Stream<Item = T> + Unpin + 'static,
    cx: &mut Context<V>,
    step: impl Fn(&mut V, T, &mut Context<V>) + 'static,
    done: impl FnOnce(&mut V, R, &mut Context<V>) + 'static,
) -> Task<()>
where
    V: 'static,
    T: 'static,
    R: Unpin + 'static,
{
    cx.spawn(async move |this, cx| {
        use futures::FutureExt as _;
        let mut task = task.fuse();
        let mut rx = rx.fuse();
        let result = loop {
            futures::select! {
                value = rx.next() => match value {
                    Some(value) => {
                        this.update(cx, |this, cx| step(this, value, cx)).ok();
                    }
                    None => break task.await,
                },
                result = task => {
                    // Steps sent just before the task returned arrive first.
                    while let Some(value) = rx.next().now_or_never().flatten() {
                        this.update(cx, |this, cx| step(this, value, cx)).ok();
                    }
                    break result;
                }
            }
        };
        this.update(cx, |this, cx| done(this, result, cx)).ok();
    })
}
