//! Keys of an epoch, the senders' counters and the receivers' store (design doc sections
//! 4.4, 4.5 and 5.5). Pure data: time comes in as a [`Duration`] since any fixed origin
//! the caller picks (a monotonic clock), and nothing here arms a timer; callers that need
//! one arm a single deadline from [`KeyStore::next_deadline`] or
//! [`PendingQueue::next_deadline`].

use std::collections::{BTreeMap, VecDeque};
use std::time::Duration;

use zeroize::Zeroizing;

use crate::aad::{ClearFields, MAX_METADATA_LEN};
use crate::error::{KeyError, OpenError, SealError};
use crate::kid::{self, Stream};
use crate::replay::ReplayWindow;
use crate::sframe::{Header, OpenKey, SealKey};
use crate::suite::SframeSuite;

/// A sender refuses to encrypt at or past this counter (design doc section 4.5).
pub const MAX_COUNTER: u64 = 1 << 48;

/// The keys of one MLS epoch for one device: the base key, which leaf is whose, and the
/// receive keys derived so far (at most one per stream per member leaf). Zeroised on drop.
pub struct EpochKeys {
    suite: SframeSuite,
    epoch: u64,
    base_key: Zeroizing<Vec<u8>>,
    index_bits: u8,
    own_leaf: u32,
    /// Leaf index to the sender id its frames are stamped with.
    leaves: BTreeMap<u32, Vec<u8>>,
    receivers: BTreeMap<u64, Receiver>,
    senders_taken: [bool; Stream::ALL.len()],
}

struct Receiver {
    key: OpenKey,
    window: ReplayWindow,
}

impl EpochKeys {
    /// The keys of `epoch` from its exported `base_key`. `leaves` maps every member leaf
    /// index to the sender id its media is stamped with ([`crate::Identity::media_user_id`]);
    /// it must contain `own_leaf`.
    pub fn new(
        suite: SframeSuite,
        epoch: u64,
        base_key: &[u8],
        own_leaf: u32,
        leaves: impl IntoIterator<Item = (u32, Vec<u8>)>,
    ) -> Result<Self, KeyError> {
        if base_key.len() != suite.key_len() {
            return Err(KeyError::KeyLength);
        }
        let leaves: BTreeMap<u32, Vec<u8>> = leaves.into_iter().collect();
        if !leaves.contains_key(&own_leaf) {
            return Err(KeyError::OwnLeafMissing);
        }
        let highest = *leaves.keys().next_back().ok_or(KeyError::OwnLeafMissing)?;
        let leaf_count = highest.checked_add(1).ok_or(KeyError::TooManyLeaves)?;
        Ok(EpochKeys {
            suite,
            epoch,
            base_key: Zeroizing::new(base_key.to_vec()),
            index_bits: kid::index_bits(leaf_count),
            own_leaf,
            leaves,
            receivers: BTreeMap::new(),
            senders_taken: [false; Stream::ALL.len()],
        })
    }

    /// The MLS epoch.
    pub fn epoch(&self) -> u64 {
        self.epoch
    }

    /// `S` of this epoch.
    pub fn index_bits(&self) -> u8 {
        self.index_bits
    }

    /// The encrypt-only key of one of this device's streams. Each stream's key is handed
    /// out once per epoch, so no two counters ever run under one KID.
    pub fn take_sender(&mut self, stream: Stream) -> Option<SenderKey> {
        let slot = &mut self.senders_taken[stream as usize];
        if *slot {
            return None;
        }
        let kid = kid::encode(stream, self.own_leaf, self.epoch, self.index_bits).ok()?;
        let key = SealKey::new(self.suite, kid, &self.base_key).ok()?;
        let user = self.leaves.get(&self.own_leaf)?.clone();
        *slot = true;
        Some(SenderKey {
            key,
            stream,
            epoch: self.epoch,
            next_ctr: 0,
            user,
        })
    }

    fn open(
        &mut self,
        clear: &ClearFields<'_>,
        header: Header,
        hlen: usize,
        frame: &[u8],
    ) -> Result<Vec<u8>, OpenError> {
        let parts =
            kid::decode(header.kid, self.index_bits).map_err(|_| OpenError::UnknownSender)?;
        if parts.stream != Stream::for_media(clear.media_type) {
            return Err(OpenError::StreamMismatch);
        }
        if parts.leaf == self.own_leaf {
            return Err(OpenError::OwnKey);
        }
        let user = self
            .leaves
            .get(&parts.leaf)
            .ok_or(OpenError::UnknownSender)?;
        // Design doc section 4.3: the KID's member must be the stamped sender.
        if user.as_slice() != clear.user_id {
            return Err(OpenError::SenderMismatch);
        }
        let mut metadata = [0u8; MAX_METADATA_LEN];
        let mlen = clear.encode_into(&mut metadata)?;
        if !self.receivers.contains_key(&header.kid) {
            let key = OpenKey::new(self.suite, header.kid, &self.base_key)
                .map_err(|_| OpenError::Auth)?;
            self.receivers.insert(
                header.kid,
                Receiver {
                    key,
                    window: ReplayWindow::default(),
                },
            );
        }
        let receiver = self.receivers.get_mut(&header.kid).ok_or(OpenError::Auth)?;
        if !receiver.window.check(header.ctr) {
            return Err(OpenError::Replayed);
        }
        let plain = receiver
            .key
            .open(header, hlen, &metadata[..mlen], frame)
            .map_err(|_| OpenError::Auth)?;
        receiver.window.accept(header.ctr);
        Ok(plain)
    }
}

impl std::fmt::Debug for EpochKeys {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("EpochKeys")
            .field("epoch", &self.epoch)
            .field("own_leaf", &self.own_leaf)
            .field("leaves", &self.leaves.len())
            .finish_non_exhaustive()
    }
}

/// The encrypt-only key and counter of one stream of this device in one epoch. It moves
/// to the thread that encodes the stream; the counter lives as long as the key, so a
/// reconnect of the media connection does not reset it.
pub struct SenderKey {
    key: SealKey,
    stream: Stream,
    epoch: u64,
    next_ctr: u64,
    user: Vec<u8>,
}

impl SenderKey {
    /// The KID.
    pub fn kid(&self) -> u64 {
        self.key.kid()
    }

    /// The epoch.
    pub fn epoch(&self) -> u64 {
        self.epoch
    }

    /// The stream.
    pub fn stream(&self) -> Stream {
        self.stream
    }

    /// The `MediaPacket.data` for `payload` (empty for a heartbeat), with `clear`
    /// authenticated. The counter goes up by one per frame and never passes 2^48.
    pub fn seal(&mut self, clear: &ClearFields<'_>, payload: &[u8]) -> Result<Vec<u8>, SealError> {
        if Stream::for_media(clear.media_type) != self.stream {
            return Err(SealError::WrongStream);
        }
        if clear.user_id != self.user.as_slice() {
            return Err(SealError::WrongSender);
        }
        if self.next_ctr >= MAX_COUNTER {
            return Err(SealError::CounterExhausted);
        }
        let mut metadata = [0u8; MAX_METADATA_LEN];
        let mlen = clear.encode_into(&mut metadata)?;
        let ctr = self.next_ctr;
        // Consume the counter before encrypting, so no failure path can reuse it.
        self.next_ctr += 1;
        Ok(self.key.seal(ctr, &metadata[..mlen], payload)?)
    }
}

impl std::fmt::Debug for SenderKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SenderKey")
            .field("kid", &self.kid())
            .field("next_ctr", &self.next_ctr)
            .finish_non_exhaustive()
    }
}

/// A receiver's keys: the current epoch, and the previous one for
/// [`KeyStore::RETENTION`] after a transition (design doc section 5.5).
#[derive(Debug, Default)]
pub struct KeyStore {
    current: Option<EpochKeys>,
    previous: Option<(EpochKeys, Duration)>,
}

impl KeyStore {
    /// How long the previous epoch's keys stay after the next epoch arrives.
    pub const RETENTION: Duration = Duration::from_secs(5);

    /// An empty store.
    pub fn new() -> Self {
        Self::default()
    }

    /// The current epoch, if any.
    pub fn current_epoch(&self) -> Option<u64> {
        self.current.as_ref().map(EpochKeys::epoch)
    }

    /// Moves to `keys` at time `now`. The current epoch becomes the previous one until
    /// `now + RETENTION`; an older previous epoch is deleted at once, as is one whose low
    /// epoch bits the new epoch reuses (RFC 9605 section 5.2).
    pub fn install(&mut self, keys: EpochKeys, now: Duration) -> Result<(), KeyError> {
        if let Some(cur) = &self.current
            && keys.epoch <= cur.epoch
        {
            return Err(KeyError::StaleEpoch);
        }
        self.previous = None;
        if let Some(old) = self.current.take()
            && kid::epoch_lsb(old.epoch) != kid::epoch_lsb(keys.epoch)
        {
            self.previous = Some((old, now + Self::RETENTION));
        }
        self.current = Some(keys);
        Ok(())
    }

    /// Deletes the previous epoch's keys once their time is up.
    pub fn expire(&mut self, now: Duration) {
        if matches!(&self.previous, Some((_, until)) if now >= *until) {
            self.previous = None;
        }
    }

    /// When the previous epoch's keys expire, if any are kept: the one deadline a caller
    /// arms.
    pub fn next_deadline(&self) -> Option<Duration> {
        self.previous.as_ref().map(|(_, until)| *until)
    }

    /// Deletes every key (hang-up).
    pub fn clear(&mut self) {
        self.current = None;
        self.previous = None;
    }

    /// Decrypts `MediaPacket.data` of a packet with clear fields `clear`. Fails unless the
    /// KID names a member of the epoch who is the stamped sender, the KID's stream is the
    /// media type, the counter is new, and the tag verifies.
    pub fn open(
        &mut self,
        clear: &ClearFields<'_>,
        data: &[u8],
        now: Duration,
    ) -> Result<Vec<u8>, OpenError> {
        self.expire(now);
        let (header, hlen) = Header::parse(data).map_err(|_| OpenError::Malformed)?;
        if data.len() < hlen + SframeSuite::TAG_LEN || header.ctr >= MAX_COUNTER {
            return Err(OpenError::Malformed);
        }
        let lsb = kid::epoch_lsb(header.kid);
        let keys = match (&mut self.current, &mut self.previous) {
            (Some(cur), _) if kid::epoch_lsb(cur.epoch) == lsb => cur,
            (_, Some((prev, _))) if kid::epoch_lsb(prev.epoch) == lsb => prev,
            _ => return Err(OpenError::NoKey),
        };
        keys.open(clear, header, hlen, data)
    }

    /// Whether a frame whose [`KeyStore::open`] found no key can go in the hold queue
    /// (design doc section 5.5): its header parses and, once an epoch is installed, its
    /// KID parses as a [`Stream`] with a leaf other than this device's under some index
    /// width up to [`HOLD_MAX_INDEX_BITS`] (or this epoch's plus one, if larger). One
    /// commit can add or remove many leaves (a batch of adds, a device that joined with
    /// others), so the frame's epoch can be more than one width from this one: the late
    /// frames of the epoch before this device joined, or the first of the next. Before
    /// the first epoch arrives there is nothing to check against, and holding is what
    /// carries the call over its first second.
    ///
    /// The next epoch's roster is not known while its commit is in flight, so the leaf is
    /// not checked against it: only the commit can add or remove leaves, and a genuine
    /// frame from a member added in that epoch must be held too. This is the cheap check
    /// the queue gets; [`PendingQueue::MAX_BYTES`] is what bounds a hostile server.
    pub fn accepts_hold(&self, data: &[u8]) -> bool {
        let Ok((header, _)) = Header::parse(data) else {
            return false;
        };
        let Some(current) = &self.current else {
            return true;
        };
        let widest = HOLD_MAX_INDEX_BITS.max(current.index_bits.saturating_add(1));
        (0..=widest.min(kid::MAX_INDEX_BITS))
            .any(|w| kid::decode(header.kid, w).is_ok_and(|parts| parts.leaf != current.own_leaf))
    }
}

/// The widest index width [`KeyStore::accepts_hold`] reads a held frame's KID with,
/// beyond this epoch's plus one: 512 leaves, well above a relay call (at most 100 people
/// and 25 guests, a few devices each).
pub const HOLD_MAX_INDEX_BITS: u8 = 9;

/// One sender's held frames with their arrival times and sizes.
type SenderQueue<T> = (Vec<u8>, VecDeque<(Duration, T, usize)>);

/// Frames held while their epoch's commit is on its way (design doc section 5.5): per
/// sender at most [`PendingQueue::HOLD`] old and [`PendingQueue::MAX_PER_SENDER`] frames,
/// at most [`PendingQueue::MAX_SENDERS`] senders and [`PendingQueue::MAX_BYTES`] in total,
/// dropped oldest first across senders.
#[derive(Debug)]
pub struct PendingQueue<T> {
    senders: Vec<SenderQueue<T>>,
    /// The sizes of every held frame added up: never above [`PendingQueue::MAX_BYTES`].
    bytes: usize,
}

impl<T> Default for PendingQueue<T> {
    fn default() -> Self {
        PendingQueue {
            senders: Vec::new(),
            bytes: 0,
        }
    }
}

impl<T> PendingQueue<T> {
    /// Longest a frame is held.
    pub const HOLD: Duration = Duration::from_secs(1);
    /// Most frames held per sender.
    pub const MAX_PER_SENDER: usize = 64;
    /// Most senders with held frames (above the 100-person cap plus guests). A new sender
    /// beyond it evicts the sender whose oldest frame is oldest.
    pub const MAX_SENDERS: usize = 128;
    /// Most bytes held across all senders. A hostile server can make the client hold a
    /// frame of an epoch that never arrives; without this, 128 senders x 64 frames x the
    /// relay's 1 MiB packet cap would be ~8 GiB. The oldest frames go first.
    pub const MAX_BYTES: usize = 16 * 1024 * 1024;

    /// An empty queue.
    pub fn new() -> Self {
        Self::default()
    }

    /// Frames held.
    pub fn len(&self) -> usize {
        self.senders.iter().map(|(_, q)| q.len()).sum()
    }

    /// True when nothing is held.
    pub fn is_empty(&self) -> bool {
        self.senders.is_empty()
    }

    /// The bytes held, each frame's size as [`PendingQueue::push`] was told it.
    pub fn held_bytes(&self) -> usize {
        self.bytes
    }

    /// Holds `item` from `sender`, received at `now`, counting `bytes` toward
    /// [`PendingQueue::MAX_BYTES`]. The oldest frames, across senders, make room; returns
    /// how many frames were dropped to do so, including `item` itself when it alone is
    /// over the cap. A `bytes` that understates the item only weakens the cap.
    pub fn push(&mut self, sender: &[u8], item: T, bytes: usize, now: Duration) -> usize {
        self.expire(now);
        if bytes > Self::MAX_BYTES {
            return 1;
        }
        let mut dropped = 0;
        if !self.senders.iter().any(|(s, _)| s.as_slice() == sender)
            && self.senders.len() >= Self::MAX_SENDERS
            && let Some(oldest) = self
                .senders
                .iter()
                .enumerate()
                .min_by_key(|(_, (_, q))| q.front().map(|(t, _, _)| *t))
                .map(|(i, _)| i)
        {
            let (_, q) = self.senders.swap_remove(oldest);
            dropped += q.len();
            self.bytes = self
                .bytes
                .saturating_sub(q.iter().map(|(_, _, b)| *b).sum());
        }
        while self.bytes + bytes > Self::MAX_BYTES {
            let Some(oldest) = self
                .senders
                .iter()
                .enumerate()
                .min_by_key(|(_, (_, q))| q.front().map(|(t, _, _)| *t))
                .map(|(i, _)| i)
            else {
                break;
            };
            let (_, q) = &mut self.senders[oldest];
            let Some((_, _, held)) = q.pop_front() else {
                break;
            };
            self.bytes = self.bytes.saturating_sub(held);
            dropped += 1;
            if q.is_empty() {
                self.senders.remove(oldest);
            }
        }
        let idx = match self
            .senders
            .iter()
            .position(|(s, _)| s.as_slice() == sender)
        {
            Some(i) => i,
            None => {
                self.senders.push((sender.to_vec(), VecDeque::new()));
                self.senders.len() - 1
            }
        };
        let queue = &mut self.senders[idx].1;
        if queue.len() >= Self::MAX_PER_SENDER
            && let Some((_, _, held)) = queue.pop_front()
        {
            self.bytes = self.bytes.saturating_sub(held);
            dropped += 1;
        }
        queue.push_back((now, item, bytes));
        self.bytes += bytes;
        dropped
    }

    /// Drops frames held for [`PendingQueue::HOLD`] or longer.
    pub fn expire(&mut self, now: Duration) {
        for (_, q) in &mut self.senders {
            while q.front().is_some_and(|(t, _, _)| now >= *t + Self::HOLD) {
                if let Some((_, _, bytes)) = q.pop_front() {
                    self.bytes = self.bytes.saturating_sub(bytes);
                }
            }
        }
        self.senders.retain(|(_, q)| !q.is_empty());
    }

    /// When the oldest held frame expires, if any.
    pub fn next_deadline(&self) -> Option<Duration> {
        self.senders
            .iter()
            .filter_map(|(_, q)| q.front().map(|(t, _, _)| *t + Self::HOLD))
            .min()
    }

    /// Takes every frame still within its hold time, each sender's in arrival order, to
    /// retry after a new epoch is installed.
    pub fn drain(&mut self, now: Duration) -> Vec<(Vec<u8>, T)> {
        self.expire(now);
        let mut out = Vec::with_capacity(self.len());
        for (sender, q) in self.senders.drain(..) {
            out.extend(q.into_iter().map(|(_, item, _)| (sender.clone(), item)));
        }
        self.bytes = 0;
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::aad::{HeartbeatFlags, MediaKind};

    #[test]
    fn a_sender_stops_at_two_to_the_48() {
        let mut keys = EpochKeys::new(
            SframeSuite::AesGcm128Sha256,
            1,
            &[1; 16],
            0,
            [(0, b"UA".to_vec())],
        )
        .unwrap();
        let mut sender = keys.take_sender(Stream::Audio).unwrap();
        let clear = ClearFields {
            media_type: MediaKind::Audio,
            key_frame: false,
            timestamp: 0.0,
            duration: 0.0,
            sequence: 0,
            video_codec: 0,
            audio_format: "",
            audio_channels: 0,
            audio_frames: 0,
            user_id: b"UA",
            heartbeat: HeartbeatFlags::default(),
        };
        sender.next_ctr = MAX_COUNTER - 1;
        let last = sender.seal(&clear, b"x").unwrap();
        assert_eq!(Header::parse(&last).unwrap().0.ctr, MAX_COUNTER - 1);
        assert_eq!(sender.seal(&clear, b"x"), Err(SealError::CounterExhausted));
        assert_eq!(sender.seal(&clear, b"x"), Err(SealError::CounterExhausted));
    }
}
