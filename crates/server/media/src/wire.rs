//! The transport seam of the relay (spec 8.6.3): what a session needs from
//! WebSocket and from WebTransport, and the one loop that serves either.

use std::future::Future;
use std::time::Duration;

use bytes::Bytes;
use protocol::{CLOSE_MEDIA_PACKET, CLOSE_MEDIA_TICKET};
use tokio::sync::{mpsc, watch};

use super::hub::{Attached, Relay};

/// How long a connection has to send its ticket.
const TICKET_WAIT: Duration = Duration::from_secs(10);
/// How long one write to a peer may take before the session is dropped.
pub const WRITE_WAIT: Duration = Duration::from_secs(10);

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
        .and_then(|t| relay.redeem(t.trim()))
        .filter(|d| d.room == call && org.is_none_or(|o| d.org == o));
    let Some(mut data) = data else {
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
    let ended: Option<u16> = loop {
        tokio::select! {
            biased;
            _ = close.changed() => break code_of(&close),
            p = packets.recv() => match p {
                Some(b) => {
                    if !wire.send(b).await {
                        break None;
                    }
                }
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
    if let Some(code) = ended {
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
