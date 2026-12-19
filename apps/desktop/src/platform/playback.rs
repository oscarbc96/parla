//! The one sound the app is playing right now. A second press must restart
//! it (`play` on a sound that is still playing does nothing), so the player
//! is held here and stopped when the next one replaces it.

/// A sound that can be stopped.
pub trait Playing {
    fn stop(&self);
}

/// Holds at most one playing sound.
pub struct Playback<P: Playing>(Option<P>);

impl<P: Playing> Default for Playback<P> {
    fn default() -> Self {
        Self(None)
    }
}

impl<P: Playing> Playback<P> {
    /// Stops the held sound, then keeps `next` (if any) alive until the next
    /// call. The caller starts `next` after this returns.
    pub fn replace(&mut self, next: Option<P>) {
        if let Some(old) = self.0.take() {
            old.stop();
        }
        self.0 = next;
    }

    /// Whether a sound is held.
    pub fn is_held(&self) -> bool {
        self.0.is_some()
    }
}
