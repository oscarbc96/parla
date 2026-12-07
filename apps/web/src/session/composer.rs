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
    fn encode(&self, t: &domain::ComposedText) -> String {
        self.encoder.encode(t)
    }
    fn decode(&self, markup: &str) -> domain::ComposedText {
        components::completion::relabel_decoded(&self.state, &self.encoder.decode(markup))
    }
}
