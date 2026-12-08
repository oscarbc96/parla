//! The session's one-shot timers. No polling and no interval: a timer exists
//! only while the reducer asked for it, fires once and is dropped (dropping
//! the task cancels it).

use super::*;

/// The one wake for the earliest typing indicator's expiry
/// (`Effect::TypingWakeAt`).
#[derive(Default)]
pub(super) struct TypingWake {
    task: Option<gpui::Task<()>>,
    /// The instant the task fires at, so an identical ask keeps it.
    at: Option<web_time::Instant>,
}

impl TypingWake {
    /// Whether a timer is armed.
    pub(super) fn armed(&self) -> bool {
        self.task.is_some()
    }
}

impl WebSession {
    /// Arms the one typing expiry timer for `at`, replacing the earlier one;
    /// `None` cancels it. Re-armed only when the instant changed.
    pub(super) fn typing_wake_at(&mut self, at: Option<web_time::Instant>, cx: &mut Context<Self>) {
        if self.typing_wake.at == at && self.typing_wake.armed() == at.is_some() {
            return;
        }
        self.typing_wake.task = None;
        self.typing_wake.at = at;
        let Some(at) = at else { return };
        let wait = at.saturating_duration_since(web_time::Instant::now());
        self.typing_wake.task = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(wait).await;
            this.update(cx, |s, cx| {
                s.typing_wake.task = None;
                s.typing_wake.at = None;
                // The timer fired, so `at` has passed: a timer that wakes
                // a hair early must not leave the indicator up.
                let now = web_time::Instant::now().max(at);
                s.apply(Input::TypingExpired { now }, cx);
            })
            .ok();
        }));
    }
}
