//! The transport seam of the relay (spec 8.6.3): what a session needs from
//! WebSocket and from WebTransport, and the one loop that serves either.

use std::future::Future;
use std::time::Duration;

use bytes::Bytes;
use protocol::{CLOSE_MEDIA_PACKET, CLOSE_MEDIA_TICKET, CLOSE_TOKEN_REVOKED};
use tokio::sync::{mpsc, watch};

use super::hub::{Attached, Relay};

/// How long a connection has to send its ticket.
const TICKET_WAIT: Duration = Duration::from_secs(10);
/// How long one write to a peer may take before the session is dropped.
pub const WRITE_WAIT: Duration = Duration::from_secs(10);
/// How long a peer whose access ended has to take the close. It gets nothing
/// else, so a peer that does not read is not kept for it.
const CUT_WAIT: Duration = Duration::from_secs(1);

/// What a transport hands the relay.
pub enum Inbound {
    Packet(Bytes),
    /// A packet over the size limit.
    TooLarge,
}

pub trait Wire: Send {
    /// The ticket the connection opens with. The default takes the first
    /// message; a transport whose first message is not necessarily the ticket
    /// overrides it. Must be safe to cancel.
    fn ticket(&mut self) -> impl Future<Output = Option<Bytes>> + Send {
        async move {
            match self.recv().await {
                Some(Inbound::Packet(b)) => Some(b),
                _ => None,
            }
        }
    }
    /// The next packet from the client; `None` when the connection is over.
    /// Must be safe to cancel between packets.
    fn recv(&mut self) -> impl Future<Output = Option<Inbound>> + Send;
    /// Sends one packet; false when the peer is gone or too slow.
    fn send(&mut self, packet: Bytes) -> impl Future<Output = bool> + Send;
    /// Ends the connection with `code`.
    fn close(&mut self, code: u16) -> impl Future<Output = ()> + Send;
    /// The ticket was spent and the session opened: what the transport held
    /// back before that (streams, flow control) may open up.
    fn admitted(&mut self) {}
}

fn code_of(close: &watch::Receiver<Option<u16>>) -> Option<u16> {
    *close.borrow()
}

/// Serves one connection: spends its ticket, joins the room, and moves
/// packets until either side ends it. `url_ticket` is a ticket the address
/// carried; without one the first message is the ticket. `call` and `org`
/// are what the address and the host say, when they say anything: the
/// ticket must match them. `addr` is the client address key, when known.
///
/// What the ticket's holder is watched with ([`Relay::watch`]) is one more
/// thing this loop waits for, no task of its own. It is waited for beside a
/// write too: packets never wait for it, and a peer that reads slowly does not
/// put it off.
pub async fn serve<W: Wire>(
    relay: &Relay,
    org: Option<&str>,
    call: &str,
    mut wire: W,
    url_ticket: Option<String>,
    addr: Option<String>,
) {
    let ticket = match url_ticket {
        Some(t) => Some(t),
        None => match tokio::time::timeout(TICKET_WAIT, wire.ticket()).await {
            Ok(Some(b)) => String::from_utf8(b.to_vec()).ok(),
            _ => None,
        },
    };
    let data = ticket
        .and_then(|t| relay.redeem_watched(t.trim()))
        .filter(|(d, _)| d.room == call && org.is_none_or(|o| d.org == o));
    let Some((mut data, access)) = data else {
        wire.close(CLOSE_MEDIA_TICKET).await;
        return;
    };
    // The person may have left the call, or changed roles in it, since the
    // ticket was issued.
    let Some(rights) = relay
        .current_rights(&data.org, &data.room, &data.user, data.rights)
        .await
    else {
        wire.close(CLOSE_MEDIA_TICKET).await;
        return;
    };
    data.rights = rights;
    let Attached {
        session,
        mut packets,
        mut close,
    } = match relay.open_session_from(&data, addr.as_deref()) {
        Ok(a) => a,
        Err(code) => {
            wire.close(code).await;
            return;
        }
    };
    // A removal or a role change that landed between the check above and the
    // session found nothing to cut or to change: ask again now that the
    // session is there. From here a role change reaches the session itself,
    // after its commit, so the loop ends on an answer that is still true: an
    // older answer that overwrote a newer role is read again and corrected.
    // No packet of the client is read before this is settled.
    while let Some(held) = relay.live_rights(&data.org, &data.room, &data.user) {
        match relay
            .current_rights(&data.org, &data.room, &data.user, held)
            .await
        {
            None => {
                relay.cut(&data.org, &data.room, &data.user);
                break;
            }
            Some(now) if now == held => break,
            Some(now) => {
                relay.set_rights(&data.org, &data.room, &data.user, now);
            }
        }
    }
    wire.admitted();
    let mut access = access.unwrap_or_else(|| Box::pin(std::future::pending()));
    let ended: Option<u16> = loop {
        tokio::select! {
            biased;
            _ = close.changed() => break code_of(&close),
            code = &mut access => break Some(code),
            p = packets.recv() => match p {
                Some(b) => tokio::select! {
                    biased;
                    sent = wire.send(b) => if !sent {
                        break None;
                    },
                    code = &mut access => break Some(code),
                },
                None => break code_of(&close),
            },
            inc = wire.recv() => match inc {
                None => break None,
                Some(Inbound::TooLarge) => break Some(CLOSE_MEDIA_PACKET),
                Some(Inbound::Packet(b)) => {
                    if let Some(code) = relay.ingest(&data.org, &data.room, session, &b) {
                        break Some(code);
                    }
                }
            },
        }
    };
    if ended == Some(CLOSE_TOKEN_REVOKED) {
        // Someone without access hears nothing more, not even what is queued.
        let _ = tokio::time::timeout(CUT_WAIT, wire.close(CLOSE_TOKEN_REVOKED)).await;
    } else if let Some(code) = ended {
        // What was already queued (a meeting that ended) goes out first.
        drain(&mut packets, &mut wire).await;
        wire.close(code).await;
    }
    relay.detach(&data.org, &data.room, session);
}

async fn drain<W: Wire>(packets: &mut mpsc::Receiver<Bytes>, wire: &mut W) {
    while let Ok(b) = packets.try_recv() {
        if !wire.send(b).await {
            break;
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex};

    use parla_server_ext::{MediaJoinRequest, MediaRights};
    use server_store::ManualClock;
    use tokio::sync::oneshot;

    use super::*;
    use crate::hub::RelayConfig;

    /// A peer that takes `room` packets and then stops reading.
    struct Stuck {
        room: usize,
        sent: Arc<Mutex<Vec<Bytes>>>,
        closed: Arc<Mutex<Option<u16>>>,
        /// Told when a write starts to wait.
        waits: mpsc::UnboundedSender<()>,
    }

    impl Wire for Stuck {
        async fn recv(&mut self) -> Option<Inbound> {
            std::future::pending().await
        }

        async fn send(&mut self, packet: Bytes) -> bool {
            if self.room == 0 {
                let _ = self.waits.send(());
                std::future::pending::<()>().await;
            }
            self.room -= 1;
            self.sent.lock().unwrap().push(packet);
            true
        }

        async fn close(&mut self, code: u16) {
            *self.closed.lock().unwrap() = Some(code);
            // The close does not reach the peer either.
            std::future::pending().await
        }
    }

    #[tokio::test]
    async fn a_peer_that_does_not_read_is_cut_when_its_access_ends() {
        let relay = Relay::new(RelayConfig::default(), Arc::new(ManualClock::new(1)));
        let ticket = |user: &str| {
            let req = MediaJoinRequest {
                org: "o",
                room: "call",
                user,
                device: user,
                base: "http://127.0.0.1:1",
                rights: MediaRights {
                    publish: true,
                    screen: true,
                    audience: false,
                },
            };
            relay.issue(&req).unwrap().0
        };
        let mine = ticket("ann");
        let (end, ended) = oneshot::channel::<()>();
        relay.watch(
            &mine,
            Box::pin(async move {
                let _ = ended.await;
                CLOSE_TOKEN_REVOKED
            }),
        );
        let (sent, closed) = (Arc::default(), Arc::default());
        let (waits, mut waiting) = mpsc::unbounded_channel();
        let wire = Stuck {
            room: 1,
            sent: Arc::clone(&sent),
            closed: Arc::clone(&closed),
            waits,
        };
        let r = relay.clone();
        let served = tokio::spawn(async move {
            serve(&r, Some("o"), "call", wire, Some(mine), None).await;
        });
        // Others come: each is a packet for the first, and one gets stuck.
        while relay.stats().sessions == 0 {
            tokio::time::timeout(Duration::from_millis(5), std::future::pending::<()>())
                .await
                .unwrap_err();
        }
        let others = ["bea", "cleo", "dan"].map(|u| {
            relay
                .open_session(&relay.redeem(&ticket(u)).unwrap())
                .unwrap()
        });
        waiting.recv().await.expect("a write that waits");
        let before: usize = sent.lock().unwrap().len();
        assert!(!served.is_finished());
        end.send(()).unwrap();
        tokio::time::timeout(CUT_WAIT * 5, served)
            .await
            .expect("the connection is let go")
            .unwrap();
        assert_eq!(*closed.lock().unwrap(), Some(CLOSE_TOKEN_REVOKED));
        assert_eq!(sent.lock().unwrap().len(), before, "it still heard");
        assert_eq!(relay.stats().sessions, others.len() as u64);
    }
}
