//! The bus: how committed events and ephemeral signals reach the sockets.
//! The built-in [`LocalBus`] calls straight into the process's fan-out; the
//! bus is a seam, so it can be replaced with another carrier of the same
//! messages.

use std::sync::{Arc, OnceLock};

use parla_protocol::{Ephemeral, Id};

use parla_server_store::EventRow;

/// One workspace of one organisation.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct WsKey {
    pub org: Id,
    pub ws: Id,
}

#[derive(Clone, Debug)]
#[allow(clippy::large_enum_variant)] // short-lived messages, one allocation either way
pub enum BusMessage {
    /// Committed rows of one workspace, in `seq` order.
    Durable { key: WsKey, rows: Vec<EventRow> },
    /// Rows of one workspace up to `seq` were committed. The receiver reads
    /// what it has not delivered from the log through `Storage`.
    Wake { key: WsKey, seq: u64 },
    /// A signal with no log row, for `audience` minus `exclude`.
    Ephemeral {
        key: WsKey,
        audience: Vec<Id>,
        exclude: Option<Id>,
        event: Ephemeral,
    },
}

/// The consumer of bus messages in this process (the seam trait of
/// `parla_server_ext`, fixed to this crate's message type).
pub trait BusSink: parla_server_ext::BusSink<BusMessage> {}
impl<T: parla_server_ext::BusSink<BusMessage> + ?Sized> BusSink for T {}

/// The bus seam (`parla_server_ext::Bus`) carrying [`BusMessage`]. Implement
/// `parla_server_ext::Bus<BusMessage>`; this trait follows by itself.
pub trait Bus: parla_server_ext::Bus<BusMessage> {}
impl<T: parla_server_ext::Bus<BusMessage> + ?Sized> Bus for T {}

/// In-process bus: publishing calls the attached sink directly.
#[derive(Default)]
pub struct LocalBus {
    sink: OnceLock<Arc<dyn parla_server_ext::BusSink<BusMessage>>>,
}

impl parla_server_ext::Bus<BusMessage> for LocalBus {
    fn publish(&self, msg: BusMessage) {
        if let Some(s) = self.sink.get() {
            s.deliver(&msg);
        }
    }

    fn attach(&self, sink: Arc<dyn parla_server_ext::BusSink<BusMessage>>) {
        let _ = self.sink.set(sink);
    }
}
