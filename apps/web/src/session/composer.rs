//! What the composer reads.

use super::*;

impl ComposerSource for WebSession {
    fn window(&self, c: &ConversationId) -> Option<&MessageWindow> {
        self.state.windows.get(c)
    }
    fn self_user(&self) -> Option<&UserId> {
        self.state.self_user.as_ref()
    }
    fn capabilities(&self) -> &Capabilities {
        &self.caps
    }
    fn read_only(&self) -> bool {
        self.state.session == domain::Session::Expired
    }
    fn recent_emoji(&self) -> Vec<domain::EmojiRef> {
        self.recent_list()
    }
    fn emoji_used(&mut self, e: domain::EmojiRef, cx: &mut gpui::App) {
        self.defer_to(cx, move |s, cx| s.use_emoji(e, cx));
    }
    fn picker_custom_emoji(&self) -> Vec<domain::CustomEmoji> {
        self.custom_emoji_list()
    }
    fn custom_emoji_image(&self, shortcode: &str) -> Option<domain::ImageRef> {
        self.custom_image(shortcode)
    }
    fn encode(&self, t: &domain::ComposedText) -> String {
        self.encoder.encode(t)
    }
    fn decode(&self, markup: &str) -> domain::ComposedText {
        components::completion::relabel_decoded(&self.state, &self.encoder.decode(markup))
    }
    fn typed(&mut self, c: ConversationId, thread: Option<MessageTs>, cx: &mut App) {
        WebSession::typed(self, c, thread, cx);
    }
    fn typing(&self, c: &ConversationId, thread: Option<&MessageTs>) -> Vec<Option<&Member>> {
        self.typers_now(c, thread)
    }
}
