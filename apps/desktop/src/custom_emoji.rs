//! Loads the workspace's custom emoji list, which turns `:codes:` into
//! pictures. A failed load keeps the list already held, is logged by kind and
//! is asked for again a few times, each wait longer than the one before. After
//! that the next change or reconnect asks anew.

use std::time::Duration;

use domain::{Input, ProviderError};
use gpui::{Context, Task};

use crate::session::WorkspaceSession;

/// The first wait; each later one is three times longer (5 s to 7 minutes).
const FIRST_WAIT: Duration = Duration::from_secs(5);
/// Tries after the first one failed.
const RETRIES: u32 = 5;

/// The load under way or waiting to be tried again.
#[derive(Default)]
pub(crate) struct ListLoad {
    /// Bumped by every request; the failure of an older one is only logged.
    seq: u64,
    /// Failures in a row since the list was last asked for anew.
    failed: u32,
    /// The one pending retry; dropping it cancels it.
    retry: Option<Task<()>>,
}

/// How long to wait after the `failed`th failure in a row, or `None` when
/// asking again cannot help or was tried often enough.
fn wait_after(failed: u32, e: &ProviderError) -> Option<Duration> {
    let refused = matches!(
        e,
        ProviderError::SessionExpired | ProviderError::NotAllowed(_) | ProviderError::Unsupported
    );
    (!refused && (1..=RETRIES).contains(&failed)).then(|| FIRST_WAIT * 3u32.pow(failed - 1))
}

impl WorkspaceSession {
    /// Asks for the list anew, replacing a retry that waits.
    pub(crate) fn load_custom_emoji(&mut self, cx: &mut Context<Self>) {
        self.emoji_load.failed = 0;
        self.ask_custom_emoji(cx);
    }

    fn ask_custom_emoji(&mut self, cx: &mut Context<Self>) {
        self.emoji_load.retry = None;
        self.emoji_load.seq += 1;
        let seq = self.emoji_load.seq;
        let p = self.provider.clone();
        self.run(
            cx,
            async move { effects::custom_emoji(&*p).await },
            move |s, r, cx| match r {
                Ok(all) => s.apply(Input::CustomEmojiLoaded(all), cx),
                Err(e) => {
                    crate::log::warn(&format!("custom emoji load failed: {}", e.kind()));
                    if seq == s.emoji_load.seq {
                        s.retry_custom_emoji(&e, cx);
                    }
                }
            },
        );
    }

    fn retry_custom_emoji(&mut self, e: &ProviderError, cx: &mut Context<Self>) {
        self.emoji_load.failed += 1;
        self.emoji_load.retry = wait_after(self.emoji_load.failed, e).map(|wait| {
            cx.spawn(async move |this, cx| {
                cx.background_executor().timer(wait).await;
                this.update(cx, |s, cx| s.ask_custom_emoji(cx)).ok();
            })
        });
    }
}
