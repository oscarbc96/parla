//! Decoded video on its way to the window: one latest-frame slot per tile,
//! never a queue.
//!
//! The video threads put a frame into a tile's slot only while the window
//! shows that tile ([`VideoFrames::set_visible`]): a hidden tile costs no
//! picture (no conversion, no buffer) and no upload. A newer frame replaces an unread one, so a
//! slow window drops frames instead of growing memory, and the media threads
//! never wait for it. Each put wakes the window once (a coalesced wake-up on
//! a one-slot channel); the window then takes the frames it shows. Rendering
//! is paced by frame arrival: no timer anywhere.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

use futures::channel::mpsc;

/// Tiles a call keeps at most (the self view plus every remote camera and
/// screen): one more than a call's stream limits add up to.
pub const MAX_TILES: usize = 24;

/// What a video stream shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum VideoKind {
    Camera,
    Screen,
}

/// This person's camera or screen, as the engine reports it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LocalVideoState {
    On,
    Off,
    /// The source or encoder could not start, or the capture stopped (the
    /// camera was unplugged).
    Failed(String),
    /// The system refused the capture permission (camera, or screen
    /// recording, which macOS applies only after a restart).
    Denied,
    /// The system would not leave Parla's own windows out of the share, so
    /// nothing is shared.
    OwnWindows,
}

/// One tile: a person's camera or screen. `user` is the person's id as the
/// call reports it; the self view is [`TileKey::own`].
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct TileKey {
    pub user: String,
    pub kind: VideoKind,
}

impl TileKey {
    pub fn new(user: impl Into<String>, kind: VideoKind) -> Self {
        Self {
            user: user.into(),
            kind,
        }
    }

    /// The self view: this person's own camera, before encoding.
    pub fn own() -> Self {
        Self::new(String::new(), VideoKind::Camera)
    }

    /// The self view of this person's own shared screen (downscaled and at a
    /// low rate).
    pub fn own_screen() -> Self {
        Self::new(String::new(), VideoKind::Screen)
    }

    pub fn is_own(&self) -> bool {
        self.user.is_empty()
    }
}

/// One decoded frame as the window paints it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VideoFrame {
    pub width: u32,
    pub height: u32,
    pub pixels: FramePixels,
}

/// The pixels of a [`VideoFrame`]. Moved, never copied, into the window.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FramePixels {
    /// BGRA, rows top to bottom, no padding (`width * height * 4` bytes):
    /// where GPUI has no way to paint YUV planes.
    Bgra(Vec<u8>),
    /// Full-range BT.601 NV12 the GPU converts while it paints.
    #[cfg(target_os = "macos")]
    Surface(crate::video::PixelSurface),
}

impl VideoFrame {
    pub fn bgra(width: u32, height: u32, bgra: Vec<u8>) -> Self {
        Self {
            width,
            height,
            pixels: FramePixels::Bgra(bgra),
        }
    }
}

#[derive(Default)]
struct Slot {
    visible: bool,
    frame: Option<VideoFrame>,
}

/// A callback the video threads register.
type Watcher = Arc<dyn Fn() + Send + Sync>;

/// The call's frame slots, shared by its video threads and the window.
pub struct VideoFrames {
    slots: Mutex<HashMap<TileKey, Slot>>,
    /// A wake-up is in flight: set by the put that sent it, cleared by the
    /// window before it takes frames.
    pending: AtomicBool,
    wake: Mutex<Option<mpsc::Sender<()>>>,
    /// Called when the set of visible tiles changes (one callback).
    visibility: Mutex<Option<Arc<dyn Fn() + Send + Sync>>>,
    /// Called when a view starts painting one tile (one watcher).
    repaint: Mutex<Option<(TileKey, Watcher)>>,
}

impl Default for VideoFrames {
    fn default() -> Self {
        Self {
            slots: Mutex::new(HashMap::new()),
            pending: AtomicBool::new(false),
            wake: Mutex::new(None),
            visibility: Mutex::new(None),
            repaint: Mutex::new(None),
        }
    }
}

impl VideoFrames {
    /// The window's wake-ups: one item per batch of new frames. A later
    /// call replaces the earlier receiver.
    pub fn subscribe(&self) -> mpsc::Receiver<()> {
        let (tx, rx) = mpsc::channel(1);
        *self.wake.lock().unwrap_or_else(PoisonError::into_inner) = Some(tx);
        self.pending.store(false, Ordering::Release);
        rx
    }

    /// Stores the one callback `set_visible` calls when the set of visible
    /// tiles actually changed; a later call replaces it.
    pub fn on_visibility(&self, f: Box<dyn Fn() + Send + Sync>) {
        *self
            .visibility
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = Some(Arc::from(f));
    }

    /// The window shows `key` (or stopped showing it). A hidden tile's frame
    /// is dropped at once and its slot is forgotten, so hidden tiles never
    /// use up [`MAX_TILES`]. A change to the visible set calls the
    /// [`on_visibility`](Self::on_visibility) callback outside the lock.
    pub fn set_visible(&self, key: &TileKey, visible: bool) {
        let changed = {
            let mut slots = self.slots.lock().unwrap_or_else(PoisonError::into_inner);
            if visible {
                if slots.len() >= MAX_TILES && !slots.contains_key(key) {
                    false
                } else {
                    let slot = slots.entry(key.clone()).or_default();
                    let changed = !slot.visible;
                    slot.visible = true;
                    changed
                }
            } else {
                // A hidden slot has no frame and no subscriber: removing it
                // keeps the cap for the tiles that are actually shown.
                slots.remove(key).is_some_and(|slot| slot.visible)
            }
        };
        if changed {
            let callback = self
                .visibility
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .clone();
            if let Some(callback) = callback {
                callback();
            }
        }
    }

    /// Calls `f` whenever a view starts painting `key` (one watcher; a later
    /// call replaces it).
    pub fn on_repaint(&self, key: TileKey, f: Box<dyn Fn() + Send + Sync>) {
        *self.repaint.lock().unwrap_or_else(PoisonError::into_inner) = Some((key, Arc::from(f)));
    }

    /// A view starts painting `key` and holds no picture of it yet.
    pub fn repaint(&self, key: &TileKey) {
        // Called outside the lock.
        let callback = self
            .repaint
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .as_ref()
            .filter(|(watched, _)| watched == key)
            .map(|(_, f)| f.clone());
        if let Some(callback) = callback {
            callback();
        }
    }

    /// The visible tiles, sorted by user then kind (deterministic).
    pub fn visible(&self) -> Vec<TileKey> {
        let slots = self.slots.lock().unwrap_or_else(PoisonError::into_inner);
        let mut keys: Vec<TileKey> = slots
            .iter()
            .filter(|(_, slot)| slot.visible)
            .map(|(key, _)| key.clone())
            .collect();
        keys.sort();
        keys
    }

    /// Whether a frame for `key` would be shown: the video thread converts
    /// and puts only then.
    pub fn wants(&self, key: &TileKey) -> bool {
        self.slots
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(key)
            .is_some_and(|s| s.visible)
    }

    /// Puts the newest frame of a shown tile, replacing an unread one, and
    /// wakes the window once. False when the tile is not shown.
    pub fn put(&self, key: &TileKey, frame: VideoFrame) -> bool {
        {
            let mut slots = self.slots.lock().unwrap_or_else(PoisonError::into_inner);
            match slots.get_mut(key) {
                Some(s) if s.visible => s.frame = Some(frame),
                _ => return false,
            }
        }
        if !self.pending.swap(true, Ordering::AcqRel) {
            let mut wake = self.wake.lock().unwrap_or_else(PoisonError::into_inner);
            match wake.as_mut().map(|w| w.try_send(())) {
                Some(Ok(())) => {}
                // A wake-up is already queued, or nobody listens.
                Some(Err(e)) if e.is_full() => {}
                _ => self.pending.store(false, Ordering::Release),
            }
        }
        true
    }

    /// The window is about to take frames: the next put wakes it again.
    pub fn begin_read(&self) {
        self.pending.store(false, Ordering::Release);
    }

    /// Takes the unread frame of `key`, if any.
    pub fn take(&self, key: &TileKey) -> Option<VideoFrame> {
        self.slots
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get_mut(key)
            .and_then(|s| s.frame.take())
    }

    /// Drops the unread frame of `key`, keeping whether it is shown (the
    /// self view while the camera restarts).
    pub fn drop_frame(&self, key: &TileKey) {
        if let Some(s) = self
            .slots
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get_mut(key)
        {
            s.frame = None;
        }
    }

    /// Forgets a tile (its stream ended).
    pub fn remove(&self, key: &TileKey) {
        self.slots
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(key);
    }

    /// Forgets every tile (the call ended).
    pub fn clear(&self) {
        self.slots
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use futures::StreamExt as _;

    fn frame(v: u8) -> VideoFrame {
        VideoFrame::bgra(2, 2, vec![v; 16])
    }

    #[test]
    fn a_hidden_tile_takes_no_frame() {
        let f = VideoFrames::default();
        let k = TileKey::new("u_bob", VideoKind::Camera);
        assert!(!f.wants(&k));
        assert!(!f.put(&k, frame(1)));
        f.set_visible(&k, true);
        assert!(f.wants(&k));
        assert!(f.put(&k, frame(1)));
        f.set_visible(&k, false);
        assert_eq!(f.take(&k), None, "hiding drops the unread frame");
    }

    #[test]
    fn the_newest_frame_wins_and_wakes_once() {
        let f = VideoFrames::default();
        let mut rx = f.subscribe();
        let k = TileKey::new("u_bob", VideoKind::Screen);
        f.set_visible(&k, true);
        for v in 1..=5 {
            assert!(f.put(&k, frame(v)));
        }
        assert_eq!(
            futures::executor::block_on(rx.next()),
            Some(()),
            "one wake-up"
        );
        assert!(rx.try_recv().is_err(), "and only one");
        f.begin_read();
        assert_eq!(f.take(&k), Some(frame(5)), "a slot, not a queue");
        assert_eq!(f.take(&k), None);
        f.put(&k, frame(6));
        assert_eq!(futures::executor::block_on(rx.next()), Some(()));
    }

    #[test]
    fn visibility_notifies_only_when_the_visible_set_changes() {
        use std::sync::atomic::AtomicUsize;

        let f = VideoFrames::default();
        let calls = Arc::new(AtomicUsize::new(0));
        let counter = calls.clone();
        f.on_visibility(Box::new(move || {
            counter.fetch_add(1, Ordering::Relaxed);
        }));
        let key = TileKey::new("u_bob", VideoKind::Camera);
        f.set_visible(&key, true);
        assert_eq!(calls.load(Ordering::Relaxed), 1);
        f.set_visible(&key, true);
        assert_eq!(calls.load(Ordering::Relaxed), 1, "already visible");
        f.set_visible(&TileKey::new("u_nobody", VideoKind::Camera), false);
        assert_eq!(calls.load(Ordering::Relaxed), 1, "unknown tile");
        f.set_visible(&key, false);
        assert_eq!(calls.load(Ordering::Relaxed), 2);
        f.set_visible(&key, false);
        assert_eq!(calls.load(Ordering::Relaxed), 2, "already hidden");
    }

    #[test]
    fn a_later_visibility_callback_replaces_the_earlier_one() {
        use std::sync::atomic::AtomicUsize;

        let f = VideoFrames::default();
        let first = Arc::new(AtomicUsize::new(0));
        let seen = first.clone();
        f.on_visibility(Box::new(move || {
            seen.fetch_add(1, Ordering::Relaxed);
        }));
        let second = Arc::new(AtomicUsize::new(0));
        let seen = second.clone();
        f.on_visibility(Box::new(move || {
            seen.fetch_add(1, Ordering::Relaxed);
        }));
        f.set_visible(&TileKey::own(), true);
        assert_eq!(first.load(Ordering::Relaxed), 0);
        assert_eq!(second.load(Ordering::Relaxed), 1);
    }

    #[test]
    fn visible_tiles_are_sorted_by_user_then_kind() {
        let f = VideoFrames::default();
        for (user, kind) in [
            ("u_carol", VideoKind::Screen),
            ("u_alice", VideoKind::Screen),
            ("u_bob", VideoKind::Camera),
            ("u_alice", VideoKind::Camera),
        ] {
            f.set_visible(&TileKey::new(user, kind), true);
        }
        assert_eq!(
            f.visible(),
            vec![
                TileKey::new("u_alice", VideoKind::Camera),
                TileKey::new("u_alice", VideoKind::Screen),
                TileKey::new("u_bob", VideoKind::Camera),
                TileKey::new("u_carol", VideoKind::Screen),
            ]
        );
        f.set_visible(&TileKey::new("u_bob", VideoKind::Camera), false);
        assert_eq!(f.visible().len(), 3);
    }

    #[test]
    fn tiles_are_bounded() {
        let f = VideoFrames::default();
        for i in 0..MAX_TILES + 5 {
            f.set_visible(&TileKey::new(format!("u{i}"), VideoKind::Camera), true);
        }
        assert!(!f.wants(&TileKey::new(
            format!("u{}", MAX_TILES + 1),
            VideoKind::Camera
        )));
        assert!(TileKey::own().is_own());
    }

    #[test]
    fn hidden_tiles_do_not_use_up_the_cap() {
        let f = VideoFrames::default();
        // A window that walks through more tiles than the cap (a call with
        // people coming and going) must keep showing new ones.
        for i in 0..MAX_TILES + 5 {
            let key = TileKey::new(format!("u{i}"), VideoKind::Camera);
            f.set_visible(&key, true);
            assert!(f.wants(&key), "tile {i} is shown");
            f.set_visible(&key, false);
            assert!(!f.wants(&key));
            assert_eq!(f.take(&key), None);
        }
        assert!(f.visible().is_empty());
        let fresh = TileKey::new("u_fresh", VideoKind::Camera);
        f.set_visible(&fresh, true);
        assert!(
            f.wants(&fresh),
            "a new tile after the old ones were hidden is shown"
        );
    }
}
