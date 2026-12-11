//! What the composer reads.

use super::*;

impl ComposerSource for WebSession {
    fn last_own_reply(&self, root: &MessageId) -> Option<(MessageId, String)> {
        components::composer::last_own_reply(
            self.state.threads.get(root)?,
            self.state.self_user.as_ref(),
        )
    }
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
    fn can_upload(&self) -> bool {
        self.attach_can_upload()
    }
    fn picks_files(&self) -> bool {
        self.can_attach()
    }
    fn pick_files(&mut self, c: ConversationId, thread: Option<MessageTs>, cx: &mut App) {
        self.open_chooser(c, thread, cx);
    }
    fn staged(
        &self,
        c: &ConversationId,
        thread: Option<&MessageTs>,
    ) -> Vec<components::StagedFile> {
        self.staged_chips(c, thread)
    }
    fn unstage(&mut self, _c: ConversationId, _thread: Option<MessageTs>, id: u64, cx: &mut App) {
        self.defer_to(cx, move |s, cx| s.unstage_file(id, cx));
    }
    fn cancel_staged(
        &mut self,
        _c: ConversationId,
        _thread: Option<MessageTs>,
        id: u64,
        cx: &mut App,
    ) {
        self.defer_to(cx, move |s, cx| s.cancel_staged_file(id, cx));
    }
    fn retry_staged(
        &mut self,
        _c: ConversationId,
        _thread: Option<MessageTs>,
        id: u64,
        cx: &mut App,
    ) {
        self.defer_to(cx, move |s, cx| s.retry_staged_file(id, cx));
    }
    fn send_staged(
        &mut self,
        c: ConversationId,
        thread: Option<MessageTs>,
        text: Option<String>,
        cx: &mut App,
    ) {
        self.defer_to(cx, move |s, cx| s.send_staged_files(c, thread, text, cx));
    }
}
