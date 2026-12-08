//! Typing: telling the provider the user types, and who else does.

use super::*;

impl WebSession {
    /// The composer saw input. Most keystrokes fall inside the throttle: the
    /// reducer is not even asked for them.
    pub(super) fn typed(&mut self, c: ConversationId, thread: Option<MessageTs>, cx: &mut App) {
        let now = web_time::Instant::now();
        if !self.state.typing_due(&c, now) {
            return;
        }
        let input = Input::Typed {
            conversation: c,
            thread,
            now,
        };
        self.defer_to(cx, move |s, cx| s.apply(input, cx));
    }

    /// The people typing in `c` (or its thread) right now.
    pub(super) fn typers_now(
        &self,
        c: &ConversationId,
        thread: Option<&MessageTs>,
    ) -> Vec<Option<&Member>> {
        let typers = self.state.typers(c, thread);
        if typers.is_empty() {
            return Vec::new();
        }
        let now = web_time::Instant::now();
        typers
            .iter()
            .filter(|t| t.active(now))
            .map(|t| self.state.members.get(&t.user))
            .collect()
    }

    /// Whether the one expiry timer is armed (none while nobody types).
    pub fn typing_wake_armed(&self) -> bool {
        self.typing_wake.armed()
    }
}
