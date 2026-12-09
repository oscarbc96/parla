//! Realtime: the bus, the socket registry and fan-out (spec 5.5).

use parla_protocol::CallRosterEntry;

mod bus;
mod fanout;

pub use bus::{Bus, BusMessage, BusSink, LocalBus, WsKey};
pub use fanout::{AccessCut, Fanout, FanoutLive, Outbound, Registration, SocketObserver};

/// A source of call rosters for frames built outside a request (the durable
/// `call_started` and `call_updated` frames).
pub trait CallRosters: Send + Sync {
    fn roster(&self, org: &str, call: &str) -> Vec<CallRosterEntry>;
}
