//! A webinar's controls: the attendee's raised hand, and for the stage the
//! attendee list with promote, demote and remove. Nothing is read unless the
//! panel is open; audience and hand signals then read the list again, one
//! read at a time.

use super::*;

/// Pages of the attendee list followed at most (the audience cap fits).
const MAX_ATTENDEE_PAGES: usize = 10;

/// An action of the call bar the server refused, said on the bar.
#[derive(Clone, Copy)]
enum BarFailure {
    Hand,
    LeaveStage,
}

/// The webinar state of the call the user is in; reset with the call.
#[derive(Default)]
pub(super) struct Webinar {
    hand: bool,
    /// A hand change is on its way: presses wait for it.
    hand_pending: bool,
    /// Counts role changes: a hand answer from before one is stale.
    hand_seq: u32,
    bar_failure: Option<BarFailure>,
    /// Raised hands in the audience, once announced.
    hands: Option<u32>,
    attendees_open: bool,
    attendees: Vec<domain::CallAttendee>,
    audience: Option<u32>,
    load: components::AttendeeLoad,
    fetching: bool,
    /// Something changed while reading: read once more.
    stale: bool,
    refused: bool,
}

impl WebSession {
    /// The user's hand is up.
    pub fn hand_raised(&self) -> bool {
        self.webinar.hand
    }

    /// The message id of the bar's refused action, if one is to be said.
    pub fn webinar_failure(&self) -> Option<&'static str> {
        self.webinar.bar_failure.map(|f| match f {
            BarFailure::Hand => "webinar-hand-failed",
            BarFailure::LeaveStage => "webinar-leave-failed",
        })
    }

    /// Raised hands in the audience (stage people are told).
    pub fn hands_raised(&self) -> u32 {
        self.webinar.hands.unwrap_or_else(|| {
            self.call
                .active()
                .and_then(|c| self.state.live_calls.get(c))
                .and_then(|h| h.webinar.as_ref())
                .map_or(0, |w| w.hands)
        })
    }

    fn webinar_target(&self) -> Option<(ConversationId, String, CallId)> {
        if !matches!(self.call, CallState::InCall { .. }) {
            return None;
        }
        self.call_role?;
        Some((
            self.call.active()?.clone(),
            self.call_remote.clone()?.to_string(),
            self.call_id?,
        ))
    }

    /// Raises or lowers the hand of an attendee.
    pub fn toggle_hand(&mut self, cx: &mut Context<Self>) {
        let Some((c, call, id)) = self.webinar_target() else {
            return;
        };
        if !self.in_audience() || self.webinar.hand_pending {
            return;
        }
        let up = !self.webinar.hand;
        self.webinar.hand = up;
        self.webinar.hand_pending = true;
        self.webinar.bar_failure = None;
        let seq = self.webinar.hand_seq;
        cx.notify();
        let p = self.provider.clone();
        cx.spawn(async move |this, cx| {
            let r = p.set_call_hand(&c, &call, up).await;
            this.update(cx, |s, cx| {
                if s.call_id != Some(id) || s.webinar.hand_seq != seq {
                    return;
                }
                s.webinar.hand_pending = false;
                if let Err(e) = r {
                    log::debug!("the hand was refused: {e}");
                    s.webinar.hand = !up;
                    s.webinar.bar_failure = Some(BarFailure::Hand);
                    cx.notify();
                }
            })
            .ok();
        })
        .detach();
    }

    /// The user's role changed: the server lowered the hand, and the audience
    /// has no list.
    pub(super) fn webinar_role_changed(&mut self) {
        self.webinar.hand = false;
        self.webinar.hand_pending = false;
        self.webinar.hand_seq = self.webinar.hand_seq.wrapping_add(1);
        self.webinar.bar_failure = None;
        self.webinar.refused = false;
        if self.in_audience() {
            self.webinar.attendees_open = false;
            self.webinar.attendees.clear();
        }
    }

    pub(super) fn webinar_signal(&mut self, ev: domain::CallSignal, cx: &mut Context<Self>) {
        match ev {
            domain::CallSignal::Audience { attendees, hands } => {
                self.webinar.audience = Some(attendees);
                self.webinar.hands = Some(hands);
                cx.notify();
                self.read_attendees(cx);
            }
            domain::CallSignal::Hand { .. } => self.read_attendees(cx),
            _ => {}
        }
    }

    /// The stage may see who is in the audience.
    pub fn can_list_attendees(&self) -> bool {
        self.webinar_target().is_some() && !self.in_audience()
    }

    pub fn attendees_open(&self) -> bool {
        self.webinar.attendees_open
    }

    pub fn toggle_attendees(&mut self, cx: &mut Context<Self>) {
        if self.webinar.attendees_open {
            self.close_attendees(cx);
        } else if self.can_list_attendees() {
            self.webinar.attendees_open = true;
            self.webinar.load = components::AttendeeLoad::Loading;
            self.webinar.refused = false;
            cx.notify();
            self.read_attendees(cx);
        }
    }

    pub fn close_attendees(&mut self, cx: &mut Context<Self>) {
        if std::mem::take(&mut self.webinar.attendees_open) {
            self.webinar.attendees.clear();
            cx.notify();
        }
    }

    fn read_attendees(&mut self, cx: &mut Context<Self>) {
        let Some((c, call, id)) = self.webinar_target() else {
            return;
        };
        if !self.webinar.attendees_open {
            return;
        }
        if self.webinar.fetching {
            self.webinar.stale = true;
            return;
        }
        self.webinar.fetching = true;
        self.webinar.stale = false;
        let p = self.provider.clone();
        cx.spawn(async move |this, cx| {
            let mut all = Vec::new();
            let mut cursor: Option<String> = None;
            let mut r = Ok(());
            for _ in 0..MAX_ATTENDEE_PAGES {
                match p.call_attendees(&c, &call, cursor.as_deref()).await {
                    Ok(page) => {
                        all.extend(page.items);
                        cursor = page.next_cursor;
                    }
                    Err(e) => r = Err(e),
                }
                if r.is_err() || cursor.is_none() {
                    break;
                }
            }
            this.update(cx, |s, cx| {
                if s.call_id != Some(id) {
                    return;
                }
                s.webinar.fetching = false;
                match r {
                    Ok(()) => {
                        s.webinar.attendees = all;
                        s.webinar.load = components::AttendeeLoad::Ready;
                    }
                    Err(e) => {
                        log::debug!("the attendee list was refused: {e}");
                        s.webinar.load = components::AttendeeLoad::Failed;
                    }
                }
                cx.notify();
                if s.webinar.stale {
                    s.read_attendees(cx);
                }
            })
            .ok();
        })
        .detach();
    }

    /// Gives `user` the role: a host any, a panelist only their own to the
    /// audience.
    pub fn set_person_role(
        &mut self,
        user: String,
        role: domain::CallRole,
        cx: &mut Context<Self>,
    ) {
        let own_step_down = role == domain::CallRole::Attendee
            && self
                .state
                .self_user
                .as_ref()
                .is_some_and(|me| *me.0 == *user)
            && self.call_role == Some(domain::CallRole::Panelist);
        if self.call_role != Some(domain::CallRole::Host) && !own_step_down {
            return;
        }
        let Some((c, call, id)) = self.webinar_target() else {
            return;
        };
        let p = self.provider.clone();
        // Leaving the stage is pressed on the bar, so its refusal shows there.
        self.moderate(
            id,
            own_step_down.then_some(BarFailure::LeaveStage),
            async move { p.set_call_role(&c, &call, &user, role).await },
            cx,
        );
    }

    /// A host removes `user` from the call.
    pub fn remove_person(&mut self, user: String, cx: &mut Context<Self>) {
        if self.call_role != Some(domain::CallRole::Host) {
            return;
        }
        let Some((c, call, id)) = self.webinar_target() else {
            return;
        };
        let p = self.provider.clone();
        self.moderate(
            id,
            None,
            async move { p.remove_call_participant(&c, &call, &user).await },
            cx,
        );
    }

    /// Steps a panelist down to the audience.
    pub fn leave_stage(&mut self, cx: &mut Context<Self>) {
        if let Some(me) = self.state.self_user.as_ref().map(|u| u.0.to_string()) {
            self.set_person_role(me, domain::CallRole::Attendee, cx);
        }
    }

    fn moderate(
        &mut self,
        id: CallId,
        on_bar: Option<BarFailure>,
        action: impl Future<Output = Result<(), domain::ProviderError>> + 'static,
        cx: &mut Context<Self>,
    ) {
        self.webinar.refused = false;
        self.webinar.bar_failure = None;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let r = action.await;
            this.update(cx, |s, cx| {
                if s.call_id != Some(id) {
                    return;
                }
                if let Err(e) = r {
                    log::debug!("the webinar action was refused: {e}");
                    match on_bar {
                        Some(f) => s.webinar.bar_failure = Some(f),
                        None => s.webinar.refused = true,
                    }
                    cx.notify();
                }
                s.read_attendees(cx);
            })
            .ok();
        })
        .detach();
    }

    /// The attendee panel's content while it is open. `copy_link` is the
    /// header's guest link button.
    pub fn attendee_model(
        &self,
        copy_link: Option<SharedString>,
    ) -> Option<components::AttendeePanelModel> {
        if !self.webinar.attendees_open || !self.can_list_attendees() {
            return None;
        }
        let c = self.call.active()?;
        let me = self.state.self_user.as_ref();
        let live = self.state.live_calls.get(c);
        let hosts = live
            .and_then(|h| h.webinar.as_ref())
            .map(|w| w.hosts.clone())
            .unwrap_or_default();
        let on_stage = live.map(|h| h.participants.clone()).unwrap_or_default();
        let stage = on_stage
            .iter()
            .map(|u| {
                let name = self
                    .state
                    .members
                    .get(u)
                    .and_then(components::best_name)
                    .unwrap_or_else(|| u.0.clone());
                components::WebinarPerson {
                    user: SharedString::from(u.0.to_string()),
                    name: SharedString::from(name.to_string()),
                    guest: u.0.starts_with("guest:"),
                    hand: false,
                    on_stage: true,
                    host: hosts.contains(u),
                    me: me == Some(u),
                }
            })
            .collect();
        let attendees: Vec<components::WebinarPerson> = self
            .webinar
            .attendees
            .iter()
            // A promotion shows on stage before the audience is read again.
            .filter(|a| !on_stage.iter().any(|u| *u.0 == *a.user))
            .map(|a| components::WebinarPerson {
                user: a.user.clone().into(),
                name: a.display_name.clone().into(),
                guest: a.guest,
                hand: a.hand,
                on_stage: false,
                host: false,
                me: false,
            })
            .collect();
        Some(components::AttendeePanelModel {
            load: self.webinar.load,
            audience: self.webinar.audience.unwrap_or(attendees.len() as u32),
            attendees,
            stage,
            moderate: self.call_role == Some(domain::CallRole::Host),
            refused: self.webinar.refused,
            copy_link,
        })
    }
}
