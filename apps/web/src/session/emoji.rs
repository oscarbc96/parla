//! Emoji: the workspace's custom emoji (loaded through the shared effects
//! call) and the emoji used in this session, for the picker's Recent row.

use super::*;

/// Recent emoji kept, newest first; the picker's Recent row shows this many.
pub const RECENT_EMOJI_MAX: usize = 36;

impl WebSession {
    /// Loads the workspace's custom emoji; the reducer keeps them. One request
    /// at a time: a request made while one is out is folded into one more load
    /// after it, and only the answer to the latest request is applied.
    pub(super) fn fetch_custom_emoji(&mut self, cx: &mut Context<Self>) {
        self.emoji_wanted += 1;
        if self.emoji_inflight.is_none() {
            self.start_emoji_load(cx);
        }
    }

    fn start_emoji_load(&mut self, cx: &mut Context<Self>) {
        let mine = self.emoji_wanted;
        self.emoji_inflight = Some(mine);
        let p = self.provider.clone();
        cx.spawn(async move |this, cx| {
            let r = ::effects::custom_emoji(&*p).await;
            this.update(cx, |s, cx| {
                s.emoji_inflight = None;
                let latest = s.emoji_wanted == mine;
                match r {
                    Ok(all) if latest => s.apply(Input::CustomEmojiLoaded(all), cx),
                    Ok(_) => {}
                    Err(e) => log::warn!("custom emoji failed: {e}"),
                }
                if !latest {
                    s.start_emoji_load(cx);
                }
            })
            .ok();
        })
        .detach();
    }

    /// The workspace's custom emoji, for the picker.
    pub(super) fn custom_emoji_list(&self) -> Vec<domain::CustomEmoji> {
        self.state.custom_emoji.values().cloned().collect()
    }

    /// The image of custom emoji `shortcode`, looked up while drawing.
    pub(super) fn custom_image(&self, shortcode: &str) -> Option<domain::ImageRef> {
        self.state
            .custom_emoji
            .get(shortcode)
            .map(|e| e.image.clone())
    }

    /// Emoji used before, newest first.
    pub(super) fn recent_list(&self) -> Vec<EmojiRef> {
        self.recent_emoji.clone()
    }

    /// Records a use of `e` (a pick, a typed shortcode or a reaction): it
    /// leads the Recent list, once, and the list stays within its cap.
    pub(super) fn use_emoji(&mut self, e: EmojiRef, cx: &mut Context<Self>) {
        let e = components::emoji_picker::canonical(e);
        self.recent_emoji
            .retain(|r| !components::emoji_picker::same_emoji(r, &e));
        self.recent_emoji.insert(0, e);
        self.recent_emoji.truncate(RECENT_EMOJI_MAX);
        cx.notify();
    }
}
