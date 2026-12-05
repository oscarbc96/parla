//! The `Bus` seam: how committed events reach the nodes holding sockets
//! (spec 5.5, 11). Generic over the message type, which the server defines.

use std::sync::Arc;

/// The node-local consumer of bus messages.
pub trait BusSink<M>: Send + Sync + 'static {
    fn deliver(&self, msg: &M);
}

/// Carries messages from the node that committed them to every node.
pub trait Bus<M>: Send + Sync + 'static {
    /// Publishes after commit. Called from the thread that committed, so it
    /// must not block.
    fn publish(&self, msg: M);
    /// Registers the node's consumer. Called once at start.
    fn attach(&self, sink: Arc<dyn BusSink<M>>);
}
