//! What the timeline reads.

use super::*;

impl TimelineSource for WebSession {
    fn arrived_live(&self, id: &MessageId) -> bool {
        self.is_arrival(id)
    }

    fn mark_unread(&mut self, id: MessageId, cx: &mut App) {
        self.defer_to(cx, move |s, cx| {
            s.apply(Input::MarkUnread(id), cx);
            cx.notify();
        });
    }

    fn open_conversation(&mut self, id: ConversationId, cx: &mut App) {
        self.defer_to(cx, move |s, cx| {
            if s.state.conversations.contains_key(&id) {
                WebSession::open(s, id, cx);
            }
        });
    }

    /// The browser app has no profile screen yet.
    fn opens_profiles(&self) -> bool {
        false
    }

    /// The browser app has no user group screen yet.
    fn opens_user_groups(&self) -> bool {
        false
    }

    /// A tab cannot open the app's windows.
    fn can_open_window(&self) -> bool {
        false
    }

    /// A call card offers Join only where the call port can act on it.
    fn has_live_call(&self, c: &ConversationId) -> bool {
        self.port.is_some() && self.state.live_calls.contains_key(c)
    }
    /// The browser has no call window: Open goes to the call bar.
    fn live_call_here(&self, c: &ConversationId) -> components::LiveCallHere {
        if self.call.active() == Some(c) {
            components::LiveCallHere::Window
        } else {
            components::LiveCallHere::Out
        }
    }
    fn join_live_call(&mut self, c: ConversationId, cx: &mut App) {
        components::LiveCallSource::join_live_call(self, c, cx)
    }

    fn window(&self, c: &ConversationId) -> Option<&MessageWindow> {
        self.state.windows.get(c)
    }
    fn previews_collapsed(&self, c: &ConversationId, _cx: &App) -> bool {
        self.state.previews_collapsed.contains(c)
    }
    fn member(&self, u: &UserId) -> Option<&Member> {
        self.state.members.get(u)
    }
    fn self_user(&self) -> Option<&UserId> {
        self.state.self_user.as_ref()
    }
    fn capabilities(&self) -> &Capabilities {
        &self.caps
    }
    fn offline(&self) -> bool {
        self.state.connection == domain::Connection::Offline
    }
    fn session_expired(&self) -> bool {
        self.state.session == domain::Session::Expired
    }
    fn history_failed(&self, c: &ConversationId) -> bool {
        self.history_failed.contains(c)
    }
    fn jump(&self) -> Option<&MessageId> {
        self.state.jump.as_ref()
    }
    fn jump_to_latest(&mut self, c: ConversationId, cx: &mut App) {
        self.defer_to(cx, move |s, cx| WebSession::jump_to_latest(s, c, cx));
    }
    fn jump_to_date(&mut self, c: ConversationId, at: MessageTs, cx: &mut App) {
        self.defer_to(cx, move |s, cx| WebSession::jump_to_date(s, c, at, cx));
    }
    fn retry_history(&mut self, c: ConversationId, cx: &mut App) {
        self.defer_to(cx, move |s, cx| {
            if s.history_failed.contains(&c) {
                s.fetch_history(c, None, cx);
            }
        });
    }
    fn load_older(&mut self, c: ConversationId, cx: &mut App) {
        self.defer_to(cx, move |s, cx| s.load_older_page(c, cx));
    }
    fn retry_send(&mut self, id: ClientMsgId, cx: &mut App) {
        self.defer_to(cx, move |s, cx| s.apply(Input::Retry(id), cx));
    }
    fn discard_send(&mut self, id: ClientMsgId, cx: &mut App) {
        self.defer_to(cx, move |s, cx| s.apply(Input::Discard(id), cx));
    }
    fn edit(&mut self, id: MessageId, text: String, cx: &mut App) {
        self.defer_to(cx, move |s, cx| s.edit_message(id, text, cx));
    }
    fn delete_file(&mut self, file: domain::FileId, cx: &mut App) {
        self.defer_to(cx, move |s, cx| s.delete_file(file, cx));
    }
    fn delete(&mut self, id: MessageId, cx: &mut App) {
        self.defer_to(cx, move |s, cx| s.delete_message(id, cx));
    }
    fn react(&mut self, id: MessageId, emoji: EmojiRef, add: bool, cx: &mut App) {
        self.defer_to(cx, move |s, cx| s.react_message(id, emoji, add, cx));
    }
    fn custom_emoji(&self) -> Vec<domain::CustomEmoji> {
        self.custom_emoji_list()
    }
    fn custom_emoji_image(&self, shortcode: &str) -> Option<domain::ImageRef> {
        self.custom_image(shortcode)
    }
    fn recent_emoji(&self) -> Vec<EmojiRef> {
        self.recent_list()
    }
    fn content(&self) -> Arc<dyn domain::ContentParser> {
        self.parser.clone()
    }
    fn conversation(&self, id: &ConversationId) -> Option<&Conversation> {
        self.state.conversations.get(id)
    }
    fn download(&mut self, file: &domain::FileRef, cx: &mut App) {
        let file = file.clone();
        self.defer_to(cx, move |s, cx| s.save_file(&file, cx));
    }
    fn open_media(&mut self, gallery: components::media_viewer::Gallery, cx: &mut App) {
        self.defer_to(cx, move |s, cx| s.request_media(gallery, cx));
    }
    fn workspace_state(&self) -> Option<&WorkspaceState> {
        Some(&self.state)
    }
    fn focus(&mut self, c: ConversationId, at_bottom: bool, window_active: bool, cx: &mut App) {
        self.defer_to(cx, move |s, cx| {
            s.apply(
                Input::Focus {
                    conversation: Some(c),
                    at_bottom,
                    window_active,
                },
                cx,
            )
        });
    }
}
