//! What the live_call bar reads.

use super::*;

impl components::LiveCallSource for WebSession {
    fn live_call(&self, c: &ConversationId) -> Option<&domain::LiveCall> {
        self.state.live_calls.get(c)
    }
    fn self_user(&self) -> Option<&UserId> {
        self.state.self_user.as_ref()
    }
    fn member(&self, u: &UserId) -> Option<&Member> {
        self.state.members.get(u)
    }
    fn join_live_call(&mut self, c: ConversationId, cx: &mut App) {
        self.defer_to(cx, move |s, cx| {
            if s.call.active() == Some(&c) {
                cx.emit(SessionEvent::FocusCall);
                return;
            }
            let live = s.state.live_calls.contains_key(&c)
                || s.state.ring.as_ref().is_some_and(|r| r.conversation == c);
            // One call at a time: as on the desktop, joining another leaves
            // this one first.
            if s.call.active().is_some() && (live || s.caps.live_calls) {
                s.leave_call(cx);
            }
            if live {
                s.join(c, cx);
            } else if s.caps.live_calls {
                // None runs here: the provider's relay join starts the call.
                s.open_call(c, false, cx);
            }
        });
    }
    fn can_start_live_call(&self) -> bool {
        self.caps.live_calls
    }
    // While a call runs (or joins) no other Join or Start is offered: one call
    // at a time.
    fn in_call_here(&self, _: &ConversationId, _: &App) -> bool {
        self.call.active().is_some()
    }
}
