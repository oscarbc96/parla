//! Frame encryption on the guest page (design doc
//! `docs/specs/2026-11-27-call-e2ee-design.md`, "D", sections 4 and 8.2).
//!
//! [`FrameKeys`] is what the page's `FrameCrypto` hook for the patched
//! `videocall-client` calls: it seals `MediaPacket.data` after encoding and opens
//! it after the packet is parsed, with the SFrame keys of `call_crypto`.
//! The clear fields of the packet (D§4.2) are authenticated through the
//! `parla-m1` metadata, rebuilt from the parsed fields on both sides (D§4.3).
//! Receivers keep a replay window per key, the current and previous epoch's
//! keys, and hold frames of an epoch whose keys have not arrived (D§5.5).
//!
//! Keys come from a [`KeySource`]: in the page, [`crate::group::GuestE2ee`],
//! the guest's MLS session over the guest socket (D§6.3). The hook is on
//! exactly when the guest socket's `admitted` frame says the call is
//! encrypted ([`crate::group::security`]); then there is no clear fallback.
//!
//! Plain Rust and tested on the host; the hook's trait impl is in the page.

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::time::Duration;

use call_crypto::{
    ClearFields, EpochKeys, HeartbeatFlags, KeyError, KeyStore, MediaKind, OpenError, PendingQueue,
    SenderKey, Stream,
};
use videocall_types::protos::media_packet::MediaPacket;
use videocall_types::protos::packet_wrapper::PacketWrapper;

/// Where the keys of each MLS epoch come from.
pub trait KeySource {
    /// The keys of the next epoch this device entered, oldest first, if any
    /// arrived since the last call.
    fn next_epoch(&mut self) -> Option<EpochKeys>;
}

/// A key source that never has keys: every frame is refused (sending) or
/// held (receiving).
#[derive(Debug, Default)]
pub struct NoKeys;

impl KeySource for NoKeys {
    fn next_epoch(&mut self) -> Option<EpochKeys> {
        None
    }
}

/// Why a frame was not sealed or opened. Neither leaks which check failed
/// to the caller beyond this.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Refusal {
    /// Opening: no key for the frame's epoch yet. The packet is held and
    /// comes back from [`FrameKeys::install`] when its epoch arrives, or is
    /// dropped after [`PendingQueue::HOLD`].
    Held,
    /// Not sealed (no key yet, bad clear fields) or not opened (forged,
    /// replayed, malformed, wrong sender or stream).
    Refused,
}

/// The clear fields of `packet` sent or stamped as `sender`
/// (`PacketWrapper.user_id`), mapped as `call_crypto::aad` documents.
/// Refused for a packet type that is not encrypted, a field that does not
/// fit the encoding, and metadata of another media type (which no sender
/// writes and the encoding would not cover).
pub fn clear_fields<'a>(
    sender: &'a [u8],
    packet: &'a MediaPacket,
) -> Result<ClearFields<'a>, Refusal> {
    let kind = MediaKind::from_proto(packet.media_type.value()).ok_or(Refusal::Refused)?;
    let audio = packet.audio_metadata.as_ref();
    let video = packet.video_metadata.as_ref();
    let heartbeat = packet.heartbeat_metadata.as_ref();
    let foreign = match kind {
        MediaKind::Audio => video.is_some() || heartbeat.is_some(),
        MediaKind::Video | MediaKind::Screen => audio.is_some() || heartbeat.is_some(),
        MediaKind::Heartbeat => audio.is_some() || video.is_some(),
        // Guests never receive or send pointer and control events (remote
        // control design doc section 5.2).
        MediaKind::Control => true,
    };
    if foreign {
        return Err(Refusal::Refused);
    }
    let sequence = match kind {
        MediaKind::Audio => audio.map_or(0, |a| a.sequence),
        MediaKind::Video | MediaKind::Screen => video.map_or(0, |v| v.sequence),
        MediaKind::Heartbeat | MediaKind::Control => 0,
    };
    let video_codec = match video {
        Some(v) => u8::try_from(v.codec.value()).map_err(|_| Refusal::Refused)?,
        None => 0,
    };
    let (audio_format, audio_channels, audio_frames) = match audio {
        Some(a) => (
            a.audio_format.as_str(),
            u16::try_from(a.audio_number_of_channels).map_err(|_| Refusal::Refused)?,
            u16::try_from(a.audio_number_of_frames).map_err(|_| Refusal::Refused)?,
        ),
        None => ("", 0, 0),
    };
    let heartbeat = heartbeat.map_or(HeartbeatFlags::default(), |h| HeartbeatFlags {
        video: h.video_enabled,
        audio: h.audio_enabled,
        screen: h.screen_enabled,
        speaking: h.is_speaking,
    });
    Ok(ClearFields {
        media_type: kind,
        key_frame: packet.frame_type == "key",
        timestamp: packet.timestamp,
        duration: packet.duration,
        sequence,
        video_codec,
        audio_format,
        audio_channels,
        audio_frames,
        user_id: sender,
        heartbeat,
    })
}

/// The bytes a held packet counts as in [`PendingQueue`]: the serialized
/// media packet it carries and its sender id.
fn held_bytes(packet: &PacketWrapper) -> usize {
    packet.data.len().saturating_add(packet.user_id.len())
}

/// A monotonic clock for the key store's retention and the hold queue.
pub type Clock = Box<dyn Fn() -> Duration>;

/// How a remote sender's frames fare (D§11.5), for its tile.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SenderState {
    /// Its frames open, or it sends nothing, or it started failing less than
    /// [`SenderState::WAIT_AFTER`] ago (the hold queue's time).
    Ok,
    /// Its frames have not opened for [`SenderState::WAIT_AFTER`]: "Waiting for keys".
    WaitingForKeys,
    /// Its frames have not opened for [`SenderState::CANT_AFTER`]: "Can't
    /// decrypt", with Retry.
    CantDecrypt,
}

impl SenderState {
    /// Failing this long shows "Waiting for keys".
    pub const WAIT_AFTER: Duration = PendingQueue::<()>::HOLD;
    /// Failing this long shows "Can't decrypt".
    pub const CANT_AFTER: Duration = Duration::from_secs(10);
    /// A sender whose last failing frame is older than this went quiet; it
    /// is not shown as failing.
    pub const QUIET: Duration = Duration::from_secs(2);
}

/// One sender's recent results.
#[derive(Clone, Copy, Debug, Default)]
struct Health {
    failing_since: Option<Duration>,
    last_failure: Duration,
}

/// The senders tracked at most, like the hold queue.
const MAX_HEALTH: usize = PendingQueue::<()>::MAX_SENDERS;

/// This device's frame keys for one call: the send key of each stream in
/// the current epoch, the receive key store, and the frames held for an
/// epoch on its way. Dropped (and the keys zeroised) with the call, or
/// earlier with [`FrameKeys::clear`].
pub struct FrameKeys {
    clock: Clock,
    state: RefCell<State>,
    /// Told when the hold queue stops being empty, so the page arms its one
    /// deadline ([`FrameKeys::next_deadline`]).
    on_hold: RefCell<Option<Box<dyn Fn()>>>,
}

#[derive(Default)]
struct State {
    /// Indexed by [`Stream`] context.
    senders: [Option<SenderKey>; Stream::ALL.len()],
    store: KeyStore,
    held: PendingQueue<PacketWrapper>,
    /// Set by [`FrameKeys::clear`]: no epoch is installed again, since its
    /// send keys would restart their counters at 0 and reuse nonces.
    closed: bool,
    /// The newest epoch held before the keys were dropped ([`FrameKeys::reset`]).
    floor: Option<u64>,
    /// Per stamped sender, bounded by [`MAX_HEALTH`].
    health: BTreeMap<Vec<u8>, Health>,
    opened: u64,
    refused: u64,
}

impl State {
    fn drop_keys(&mut self) {
        // An epoch up to the last one held is never installed again: its send keys would
        // start their counters at 0 again and reuse nonces.
        self.floor = self.floor.max(self.store.current_epoch());
        self.senders = Default::default();
        self.store.clear();
        self.held = PendingQueue::new();
        self.health.clear();
    }
}

impl FrameKeys {
    /// No keys yet: every frame is refused (sending) or held (receiving)
    /// until [`FrameKeys::install`].
    pub fn new(clock: Clock) -> Self {
        FrameKeys {
            clock,
            state: RefCell::new(State::default()),
            on_hold: RefCell::new(None),
        }
    }

    /// The clock these keys run on.
    pub fn now(&self) -> Duration {
        (self.clock)()
    }

    /// Called (outside any borrow of the keys) when a frame is held while
    /// none was: the page then arms one timer for [`FrameKeys::next_deadline`].
    pub fn set_on_hold(&self, f: Box<dyn Fn()>) {
        *self.on_hold.borrow_mut() = Some(f);
    }

    /// How `sender`'s frames fare now.
    pub fn sender_state(&self, sender: &[u8]) -> SenderState {
        let now = (self.clock)();
        let state = self.state.borrow();
        let Some(h) = state.health.get(sender) else {
            return SenderState::Ok;
        };
        let Some(since) = h.failing_since else {
            return SenderState::Ok;
        };
        if now.saturating_sub(h.last_failure) > SenderState::QUIET {
            return SenderState::Ok;
        }
        let failing = now.saturating_sub(since);
        if failing >= SenderState::CANT_AFTER {
            SenderState::CantDecrypt
        } else if failing >= SenderState::WAIT_AFTER {
            SenderState::WaitingForKeys
        } else {
            SenderState::Ok
        }
    }

    /// Frames opened and frames refused (forged, replayed, malformed, wrong
    /// sender) so far; held frames are neither.
    pub fn totals(&self) -> (u64, u64) {
        let state = self.state.borrow();
        (state.opened, state.refused)
    }

    /// The current epoch, if any.
    pub fn epoch(&self) -> Option<u64> {
        self.state.borrow().store.current_epoch()
    }

    /// Moves to the epoch of `keys`: its send keys replace the old ones at
    /// once (D§5.5), the previous epoch's receive keys stay for
    /// [`KeyStore::RETENTION`]. Refused for an epoch not newer than the
    /// current one and after [`FrameKeys::clear`]: either would hand out a
    /// send key whose counter starts again at 0. Returns the held packets still within their
    /// hold time, in arrival order per sender, to hand back to the client.
    pub fn install(&self, mut keys: EpochKeys) -> Result<Vec<PacketWrapper>, KeyError> {
        let now = (self.clock)();
        let mut state = self.state.borrow_mut();
        if state.closed
            || state
                .store
                .current_epoch()
                .max(state.floor)
                .is_some_and(|cur| keys.epoch() <= cur)
        {
            return Err(KeyError::StaleEpoch);
        }
        let senders = Stream::ALL.map(|s| keys.take_sender(s));
        state.store.install(keys, now)?;
        state.senders = senders;
        Ok(state.held.drain(now).into_iter().map(|(_, p)| p).collect())
    }

    /// Installs every epoch `source` has, oldest first; returns the held
    /// packets to hand back. A stale epoch is skipped.
    pub fn refresh(&self, source: &mut dyn KeySource) -> Vec<PacketWrapper> {
        let mut out = Vec::new();
        while let Some(keys) = source.next_epoch() {
            if let Ok(released) = self.install(keys) {
                out = released;
            }
        }
        out
    }

    /// Deletes every key and held frame (hang-up). For good: a later
    /// [`FrameKeys::install`] is refused, so one `FrameKeys` must live as
    /// long as the call (across reconnects), never one per connection.
    pub fn clear(&self) {
        let mut state = self.state.borrow_mut();
        state.closed = true;
        state.drop_keys();
    }

    /// Deletes every key and held frame like [`FrameKeys::clear`], but not for good: the
    /// device is out of the group for now (it is joining again) and a later
    /// [`FrameKeys::install`] of a newer epoch (the one it joins) is accepted. Sealing and
    /// opening are refused until then.
    pub fn reset(&self) {
        self.state.borrow_mut().drop_keys();
    }

    /// Drops the sending keys and keeps the receive ones: the device moved to a webinar's
    /// audience. Sealing is refused until an epoch whose keys carry sending keys is
    /// installed; the current epoch's are never made again (their counters would restart).
    pub fn stop_sending(&self) {
        self.state.borrow_mut().senders = Default::default();
    }

    /// Like [`FrameKeys::reset`], and forgets the epochs held before: the call's group was
    /// replaced (the server reset an orphaned one) and the new group's epochs begin again
    /// at 0. Its keys are new, so a send counter that starts again at 0 reuses no nonce.
    /// Still refused after [`FrameKeys::clear`].
    pub fn restart(&self) {
        let mut state = self.state.borrow_mut();
        state.drop_keys();
        state.floor = None;
    }

    /// The next time [`FrameKeys::expire`] has work: previous epoch keys or
    /// a held frame running out. The one deadline a caller arms.
    pub fn next_deadline(&self) -> Option<Duration> {
        let state = self.state.borrow();
        [state.store.next_deadline(), state.held.next_deadline()]
            .into_iter()
            .flatten()
            .min()
    }

    /// Drops what has run out (also done on every call to `open`).
    pub fn expire(&self) {
        let now = (self.clock)();
        let mut state = self.state.borrow_mut();
        state.store.expire(now);
        state.held.expire(now);
    }

    /// Frames held now.
    pub fn held(&self) -> usize {
        self.state.borrow().held.len()
    }

    /// The sealed `data` for `packet` (its `data` the payload), sent as
    /// `sender`.
    pub fn seal(&self, sender: &[u8], packet: &MediaPacket) -> Result<Vec<u8>, Refusal> {
        let clear = clear_fields(sender, packet)?;
        let stream = Stream::for_media(clear.media_type);
        let mut state = self.state.borrow_mut();
        let key = state.senders[stream as usize]
            .as_mut()
            .ok_or(Refusal::Refused)?;
        key.seal(&clear, &packet.data).map_err(|_| Refusal::Refused)
    }

    /// The payload of `media`, the parsed `MediaPacket` of the received
    /// `packet`, whose stamped `user_id` must be the sender the key names.
    pub fn open(&self, packet: &PacketWrapper, media: &MediaPacket) -> Result<Vec<u8>, Refusal> {
        let now = (self.clock)();
        let clear = clear_fields(&packet.user_id, media)?;
        let mut state = self.state.borrow_mut();
        state.held.expire(now);
        let result = match state.store.open(&clear, &media.data, now) {
            Ok(payload) => Ok(payload),
            Err(OpenError::NoKey) if state.store.accepts_hold(&media.data) => {
                state
                    .held
                    .push(&packet.user_id, packet.clone(), held_bytes(packet), now);
                Err(Refusal::Held)
            }
            Err(_) => Err(Refusal::Refused),
        };
        let first_held = result == Err(Refusal::Held) && state.held.len() == 1;
        state.note(&packet.user_id, &result, now);
        drop(state);
        if first_held && let Some(f) = self.on_hold.borrow().as_ref() {
            f();
        }
        result
    }
}

impl State {
    fn note(&mut self, sender: &[u8], result: &Result<Vec<u8>, Refusal>, now: Duration) {
        match result {
            Ok(_) => self.opened += 1,
            Err(Refusal::Refused) => self.refused += 1,
            Err(Refusal::Held) => {}
        }
        if !self.health.contains_key(sender) {
            if result.is_ok() {
                return;
            }
            if self.health.len() >= MAX_HEALTH {
                // Forget a sender that is fine, else any.
                let k = self
                    .health
                    .iter()
                    .find(|(_, h)| h.failing_since.is_none())
                    .or_else(|| self.health.iter().next())
                    .map(|(k, _)| k.clone());
                if let Some(k) = k {
                    self.health.remove(&k);
                }
            }
        }
        let h = self.health.entry(sender.to_vec()).or_default();
        if result.is_ok() {
            h.failing_since = None;
        } else {
            if h.failing_since.is_none() || now.saturating_sub(h.last_failure) > SenderState::QUIET
            {
                h.failing_since = Some(now);
            }
            h.last_failure = now;
        }
    }
}

impl std::fmt::Debug for FrameKeys {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("FrameKeys")
            .field("epoch", &self.epoch())
            .field("held", &self.held())
            .finish_non_exhaustive()
    }
}

/// A key source fed by one static test key, for tests only (never in a
/// shipped bundle): one epoch with a fixed base key and a given roster.
#[cfg(test)]
pub struct StaticTestKeys {
    epoch: Option<EpochKeys>,
}

#[cfg(test)]
impl StaticTestKeys {
    /// The test base key.
    pub const BASE_KEY: [u8; 16] = *b"parla-test-key!!";

    /// Epoch `epoch` under [`StaticTestKeys::BASE_KEY`], this device at
    /// `own_leaf`, `leaves` mapping leaf indices to stamped sender ids.
    pub fn new(epoch: u64, own_leaf: u32, leaves: &[(u32, &[u8])]) -> Self {
        let keys = EpochKeys::new(
            call_crypto::SFRAME_SUITE,
            epoch,
            &Self::BASE_KEY,
            own_leaf,
            leaves.iter().map(|(l, u)| (*l, u.to_vec())),
        )
        .expect("test roster");
        StaticTestKeys { epoch: Some(keys) }
    }
}

#[cfg(test)]
impl KeySource for StaticTestKeys {
    fn next_epoch(&mut self) -> Option<EpochKeys> {
        self.epoch.take()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_static_test_source_gives_one_epoch_then_nothing() {
        let mut source = StaticTestKeys::new(3, 0, &[(0, b"guest:a"), (1, b"U1")]);
        let keys = FrameKeys::new(Box::new(|| Duration::ZERO));
        assert!(keys.refresh(&mut source).is_empty());
        assert_eq!(keys.epoch(), Some(3));
        assert!(source.next_epoch().is_none());
    }
}
