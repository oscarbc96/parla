//! Pointers and remote control of P§9.5.4 (`call_control`): sealed control
//! packets (media type 64) the relay forwards between members only. The
//! suite builds the packets of the wire format by hand (protocol buffers,
//! three fields each) and fakes the SFrame frame with a well-formed header
//! and a tag's worth of filler: the relay checks the framing, never a key.

use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use tokio_tungstenite::tungstenite::Message;

use super::kept::{guest_next, guest_socket, media_socket};
use crate::ctx::{Ctx, id_of};
use crate::{Res, chk, ensure, skip};

pub fn reg(v: &mut Vec<crate::Check>) {
    chk!(
        v,
        "P9.5.4-control-members",
        Must,
        Some("call_control"),
        2,
        "a sealed control packet reaches its target, saying who sent it; an unsealed or oversized one is dropped",
        members
    );
    chk!(
        v,
        "P9.5.4-control-guests",
        Must,
        Some("call_control"),
        2,
        "a guest never receives a control packet, and a guest's control packet reaches nobody",
        guests
    );
}

pub(super) type Ws =
    tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>;

const CONTROL: u64 = 64;
pub(super) const AUDIO: u64 = 2;
const MEDIA: u64 = 3;

// ------------------------------------------------- protocol buffers by hand

fn varint(mut n: u64, out: &mut Vec<u8>) {
    while n >= 0x80 {
        out.push((n as u8) | 0x80);
        n >>= 7;
    }
    out.push(n as u8);
}

fn bytes_field(field: u64, b: &[u8], out: &mut Vec<u8>) {
    if b.is_empty() {
        return;
    }
    varint(field << 3 | 2, out);
    varint(b.len() as u64, out);
    out.extend_from_slice(b);
}

/// A `PacketWrapper` of type `MEDIA` holding a `MediaPacket`.
pub(super) fn packet(media_type: u64, user_id: &str, data: &[u8]) -> Vec<u8> {
    let mut m = vec![];
    if media_type != 0 {
        varint(1 << 3, &mut m);
        varint(media_type, &mut m);
    }
    bytes_field(2, user_id.as_bytes(), &mut m);
    bytes_field(3, data, &mut m);
    let mut w = vec![];
    varint(1 << 3, &mut w);
    varint(MEDIA, &mut w);
    bytes_field(3, &m, &mut w);
    w
}

/// A well-formed SFrame frame (config byte with KID and CTR in it, then a
/// tag's worth or more), its bytes after the header being `marker`.
fn sealed(marker: &[u8]) -> Vec<u8> {
    let mut v = vec![0b0100_0001];
    v.extend_from_slice(marker);
    v.resize(v.len().max(1 + 16), 0);
    v
}

/// The fields of a message: number to (varint, bytes).
fn fields(mut b: &[u8]) -> Option<Vec<(u64, u64, Vec<u8>)>> {
    fn read_varint(b: &mut &[u8]) -> Option<u64> {
        let mut n = 0u64;
        for shift in (0..64).step_by(7) {
            let (&x, rest) = b.split_first()?;
            *b = rest;
            n |= u64::from(x & 0x7f) << shift;
            if x & 0x80 == 0 {
                return Some(n);
            }
        }
        None
    }
    let mut out = vec![];
    while !b.is_empty() {
        let tag = read_varint(&mut b)?;
        let (field, wt) = (tag >> 3, tag & 7);
        match wt {
            0 => out.push((field, read_varint(&mut b)?, vec![])),
            1 | 5 => {
                let n = if wt == 1 { 8 } else { 4 };
                b = b.get(n..)?;
            }
            2 => {
                let n = read_varint(&mut b)? as usize;
                out.push((field, 0, b.get(..n)?.to_vec()));
                b = &b[n..];
            }
            _ => return None,
        }
    }
    Some(out)
}

/// A media packet as received: (wrapper sender, media type, media sender or
/// target, data), or `None` for another packet type.
pub(super) struct Got {
    pub(super) from: String,
    pub(super) media_type: u64,
    pub(super) user: String,
    pub(super) data: Vec<u8>,
}

pub(super) fn media_of(raw: &[u8]) -> Option<Got> {
    let w = fields(raw)?;
    let ty = w.iter().find(|f| f.0 == 1).map_or(0, |f| f.1);
    if ty != MEDIA {
        return None;
    }
    let text = |fs: &[(u64, u64, Vec<u8>)], n| {
        fs.iter()
            .find(|f| f.0 == n)
            .map(|f| String::from_utf8_lossy(&f.2).into_owned())
            .unwrap_or_default()
    };
    let inner = w.iter().find(|f| f.0 == 3).map(|f| f.2.clone())?;
    let m = fields(&inner)?;
    Some(Got {
        from: text(&w, 2),
        media_type: m.iter().find(|f| f.0 == 1).map_or(0, |f| f.1),
        user: text(&m, 2),
        data: m
            .iter()
            .find(|f| f.0 == 3)
            .map(|f| f.2.clone())
            .unwrap_or_default(),
    })
}

// ------------------------------------------------------------------ sockets

pub(super) async fn send(s: &mut Ws, p: Vec<u8>) -> Res {
    s.send(Message::Binary(p.into()))
        .await
        .map_err(|e| format!("send on the media socket: {e}"))?;
    Ok(())
}

/// The first packet (the session), so the session is in the room.
pub(super) async fn opened(s: &mut Ws) -> Res {
    let wait = std::time::Duration::from_secs(10);
    loop {
        match tokio::time::timeout(wait, s.next()).await {
            Ok(Some(Ok(Message::Binary(_)))) => return Ok(()),
            Ok(Some(Ok(Message::Close(f)))) => {
                return Err(format!("the media socket closed: {f:?}").into());
            }
            Ok(Some(Ok(_))) => {}
            _ => return Err("the media socket said nothing".into()),
        }
    }
}

/// Media packets received until one matches `last`, in order.
pub(super) async fn until(
    s: &mut Ws,
    what: &str,
    mut last: impl FnMut(&Got) -> bool,
) -> Result<Vec<Got>, crate::Fail> {
    let wait = std::time::Duration::from_secs(10);
    let mut seen = vec![];
    loop {
        match tokio::time::timeout(wait, s.next()).await {
            Ok(Some(Ok(Message::Binary(b)))) => {
                if let Some(g) = media_of(&b) {
                    let done = last(&g);
                    seen.push(g);
                    if done {
                        return Ok(seen);
                    }
                }
            }
            Ok(Some(Ok(Message::Close(f)))) => {
                return Err(format!("the media socket closed: {f:?}").into());
            }
            Ok(Some(Ok(_))) => {}
            _ => {
                return Err(format!(
                    "{what} never arrived ({} media packets before it)",
                    seen.len()
                )
                .into());
            }
        }
    }
}

pub(super) fn websocket(join: &Value) -> Result<(String, String), crate::Fail> {
    let t = join["transports"]
        .as_array()
        .and_then(|ts| ts.iter().find(|t| t["kind"] == "websocket"))
        .ok_or_else(|| format!("no websocket transport: {join}"))?;
    Ok((
        t["url"].as_str().unwrap_or_default().to_owned(),
        t["ticket"].as_str().unwrap_or_default().to_owned(),
    ))
}

/// User 0 starts a call with user 1, who joins; both media sockets open.
async fn two_members(c: &Ctx) -> Result<(String, Ws, Ws), crate::Fail> {
    let conv = c.channel(0, "channel", &[1]).await?;
    let started = c
        .post(0, &c.w(&format!("/conversations/{conv}/calls")), json!({}))
        .await?
        .ok(201)?;
    let id = id_of(&started["call"]);
    let joined = c
        .post(1, &c.w(&format!("/calls/{id}/join")), json!({}))
        .await?
        .ok(200)?;
    let (ua, ta) = websocket(&started["join"])?;
    let (ub, tb) = websocket(&joined["join"])?;
    let mut a = media_socket(&ua, &ta).await?;
    opened(&mut a).await?;
    let mut b = media_socket(&ub, &tb).await?;
    opened(&mut b).await?;
    Ok((id, a, b))
}

async fn leave(c: &Ctx, id: &str) -> Res {
    for u in [1, 0] {
        c.post(u, &c.w(&format!("/calls/{id}/leave")), json!({}))
            .await?;
    }
    Ok(())
}

// ------------------------------------------------------------------- checks

async fn members(c: &Ctx) -> Res {
    let (id, mut a, mut b) = two_members(c).await?;
    let (alice, bob) = (c.uid(0).to_owned(), c.uid(1).to_owned());
    // Unsealed, then over 1 KiB: both dropped.
    send(&mut a, packet(CONTROL, &bob, b"unsealed pointer")).await?;
    send(&mut a, packet(CONTROL, &bob, &sealed(&[7u8; 1100]))).await?;
    send(&mut a, packet(CONTROL, &bob, &sealed(b"to bob"))).await?;
    send(&mut a, packet(CONTROL, "", &sealed(b"to everyone"))).await?;
    let got = until(&mut b, "the broadcast at bob", |g| {
        g.data == sealed(b"to everyone")
    })
    .await?;
    let controls: Vec<&Got> = got.iter().filter(|g| g.media_type == CONTROL).collect();
    ensure!(
        controls.len() == 2 && controls[0].data == sealed(b"to bob"),
        "only the two sealed packets of the right size arrive, in order; got {} control packets",
        controls.len()
    );
    for g in &controls {
        ensure!(
            g.from == alice && g.user == alice,
            "a control packet names its sender, not its target: wrapper `{}`, media `{}`",
            g.from,
            g.user
        );
    }
    leave(c, &id).await
}

async fn guests(c: &Ctx) -> Res {
    if !c.has_cap("call_guests") {
        skip!("capability `call_guests` not advertised: no guest to check");
    }
    let (id, mut a, mut b) = two_members(c).await?;
    let made = c
        .post(0, &c.w(&format!("/calls/{id}/guest-links")), json!({}))
        .await?
        .ok(201)?;
    let code = made["url"]
        .as_str()
        .and_then(|u| u.rsplit('/').next())
        .unwrap_or_default()
        .to_owned();
    let r = c
        .send(
            None,
            "POST",
            &format!("/v1/call-guests/{code}"),
            Some(json!({"display_name": "Guesty"})),
        )
        .await?
        .ok(201)?;
    let guest = r["guest_id"].as_str().unwrap_or_default().to_owned();
    let secret = r["guest_secret"].as_str().unwrap_or_default().to_owned();
    let mut gs = guest_socket(c, &secret).await?;
    c.post(
        0,
        &c.w(&format!("/calls/{id}/guests/{guest}/admit")),
        json!({}),
    )
    .await?
    .ok(204)?;
    let mut admitted = None;
    for _ in 0..8 {
        let Some(f) = guest_next(&mut gs).await else {
            break;
        };
        if f["type"] == "admitted" {
            admitted = Some(f);
            break;
        }
    }
    let admitted = admitted.ok_or("the guest was never admitted")?;
    let (url, ticket) = websocket(&admitted)?;
    let mut g = media_socket(&url, &ticket).await?;
    opened(&mut g).await?;
    // A broadcast and one aimed at the guest, then audio as a fence.
    let them = format!("guest:{guest}");
    send(&mut a, packet(CONTROL, "", &sealed(b"to everyone"))).await?;
    send(&mut a, packet(CONTROL, &them, &sealed(b"to the guest"))).await?;
    send(&mut a, packet(AUDIO, "", b"fence from alice")).await?;
    let seen = until(&mut g, "alice's audio at the guest", |m| {
        m.data == b"fence from alice"
    })
    .await?;
    ensure!(
        seen.iter().all(|m| m.media_type != CONTROL),
        "a guest received a control packet"
    );
    // The guest's own control packet reaches no member.
    send(&mut g, packet(CONTROL, "", &sealed(b"from the guest"))).await?;
    send(&mut g, packet(AUDIO, "", b"fence from the guest")).await?;
    let seen = until(&mut b, "the guest's audio at bob", |m| {
        m.data == b"fence from the guest"
    })
    .await?;
    let controls: Vec<&Got> = seen.iter().filter(|m| m.media_type == CONTROL).collect();
    ensure!(
        controls.len() == 1 && controls[0].data == sealed(b"to everyone"),
        "a member gets the member's broadcast and nothing of the guest; got {} control packets",
        controls.len()
    );
    c.delete(0, &c.w(&format!("/calls/{id}/guests/{guest}")))
        .await?;
    leave(c, &id).await
}
