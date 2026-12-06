//! Realtime: the bus, the socket registry and fan-out (spec 5.5).

mod bus;
mod fanout;

pub use bus::{Bus, BusMessage, BusSink, LocalBus, WsKey};
pub use fanout::{AccessCut, Fanout, FanoutLive, Outbound, Registration, SocketObserver};
