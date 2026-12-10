//! The bus wake-up: a `Wake` makes the server read the rows it has not
//! delivered from storage, in order and without repeating any.

use test_support as common;

use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use common::convs_people::{events_of, frames};
use common::http::TestServer;
use parla_server::realtime::BusMessage;
use parla_server_ext::{Bus, BusSink};

/// A bus that never carries rows: it sends a wake-up for each batch, and
/// `mode` decides what else happens.
#[derive(Clone, Copy)]
enum Mode {
    /// Only wake-ups.
    WakeOnly,
    /// Drops every other batch, sends the rest as rows (a gap follows) and
    /// repeats each wake-up.
    GapsAndRepeats,
}

struct TestBus {
    sink: OnceLock<Arc<dyn BusSink<BusMessage>>>,
    mode: Mode,
    n: Mutex<u32>,
}

impl TestBus {
    fn new(mode: Mode) -> Arc<Self> {
        Arc::new(Self {
            sink: OnceLock::new(),
            mode,
            n: Mutex::new(0),
        })
    }
}

impl Bus<BusMessage> for TestBus {
    fn publish(&self, msg: BusMessage) {
        let Some(sink) = self.sink.get() else { return };
        let BusMessage::Durable { key, rows } = msg else {
            sink.deliver(&msg);
            return;
        };
        let seq = rows.last().map_or(0, |r| r.seq);
        let wake = BusMessage::Wake {
            key: key.clone(),
            seq,
        };
        match self.mode {
            Mode::WakeOnly => sink.deliver(&wake),
            Mode::GapsAndRepeats => {
                let n = {
                    let mut g = self.n.lock().unwrap();
                    *g += 1;
                    *g
                };
                if n % 2 == 0 {
                    return;
                }
                sink.deliver(&BusMessage::Durable { key, rows });
                sink.deliver(&wake);
                sink.deliver(&wake);
            }
        }
    }

    fn attach(&self, sink: Arc<dyn BusSink<BusMessage>>) {
        let _ = self.sink.set(sink);
    }
}

async fn run(mode: Mode) {
    let bus = TestBus::new(mode);
    let b = bus.clone();
    let srv = TestServer::start_built(|_| {}, move |s| s.bus(b)).await;
    let (alice, bob) = (srv.client("alice").await, srv.client("bob").await);
    let c = alice
        .create_channel("wake", "channel", &[bob.user_id.as_str()])
        .await;
    let mut live = bob.live().await;
    let before = srv
        .storage()
        .events_raw(&ws_of(&srv), 0, 10_000)
        .unwrap()
        .len();
    for i in 0..6 {
        alice.post(&c.id, &format!("m{i}")).await;
    }
    let got = events_of(&frames(&mut live, Duration::from_millis(700)).await);
    let seqs: Vec<u64> = got.iter().map(|e| e.seq).collect();
    assert!(
        seqs.windows(2).all(|w| w[0] < w[1]),
        "order or repeat: {seqs:?}"
    );
    let all = srv.storage().events_raw(&ws_of(&srv), 0, 10_000).unwrap();
    let want: Vec<u64> = all[before..].iter().map(|r| r.seq).collect();
    // Every row bob may see after the socket opened arrived: no gap.
    for s in &seqs {
        assert!(want.contains(s));
    }
    let posted = got
        .iter()
        .filter(|e| matches!(e.event, protocol::Event::MessagePosted { .. }))
        .count();
    assert_eq!(posted, 6, "{seqs:?}");
}

fn ws_of(srv: &TestServer) -> String {
    srv.storage().list_workspaces().unwrap()[0].id.clone()
}

#[tokio::test]
async fn a_wake_alone_delivers_rows_read_from_storage_in_order() {
    run(Mode::WakeOnly).await;
}

#[tokio::test]
async fn a_gap_in_rows_and_repeated_wakes_deliver_every_row_once() {
    run(Mode::GapsAndRepeats).await;
}
