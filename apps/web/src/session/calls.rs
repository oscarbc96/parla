//! The session's call: joining, reports, video, guest links and the call bar.

use super::*;

impl WebSession {
    /// Asks the provider for the relay join of `c` (starting a webinar there
    /// when `webinar`, as its host) and hands it to the port.
    pub(super) fn open_call(&mut self, c: ConversationId, webinar: bool, cx: &mut Context<Self>) {
        let Some(port) = self.port.clone() else {
            return;
        };
        if self.call.active().is_some() {
            return;
        }
        // A failed call still held by the port is let go first.
        self.forget_call();
        self.last_call += 1;
        let id = CallId(self.last_call);
        self.call_id = Some(id);
        self.joined_live_call = self
            .state
            .live_calls
            .get(&c)
            .map(|h| h.id.clone())
            .or_else(|| self.answered_ring.take());
        self.call = CallState::Joining {
            conversation: c.clone(),
        };
        cx.notify();
        let p = self.provider.clone();
        cx.spawn(async move |this, cx| {
            let r = if webinar {
                p.start_webinar(&c, &domain::WebinarStart::default()).await
            } else {
                p.relay_call_join(&c).await
            };
            this.update(cx, |s, cx| {
                // Left, ended or replaced meanwhile: the join is not wanted.
                if s.call_id != Some(id) || s.call.active() != Some(&c) {
                    // The provider made it (the start or join took effect
                    // there): say we are not in it, unless a newer call is
                    // already in this conversation.
                    if r.is_ok() && s.call.active() != Some(&c) {
                        s.tell_provider_left(&c, cx);
                    }
                    return;
                }
                match r {
                    Ok(mut join) => {
                        s.call_remote = Some(join.call_id.clone());
                        // Only a webinar's join has signals.
                        s.call_role = join.signals.is_some().then_some(join.role);
                        s.call_signals =
                            join.signals.take().map(|sig| s.follow_signals(id, sig, cx));
                        s.handed = true;
                        port.join(&c, join, id);
                    }
                    Err(e) => {
                        log::debug!("the call join was refused: {e}");
                        log::warn!("the call join was refused");
                        s.call = CallState::Failed {
                            conversation: c,
                            interrupted: false,
                        };
                        cx.notify();
                    }
                }
            })
            .ok();
        })
        .detach();
    }

    /// Reads the signals of the webinar joined as `call` until it is over.
    fn follow_signals(
        &self,
        call: CallId,
        signals: domain::CallSignals,
        cx: &mut Context<Self>,
    ) -> gpui::Task<()> {
        let mut signals = signals.0;
        cx.spawn(async move |this, cx| {
            while let Some(ev) = signals.next().await {
                if this
                    .update(cx, |s, cx| s.call_signal(call, ev, cx))
                    .is_err()
                {
                    break;
                }
            }
        })
    }

    fn call_signal(&mut self, call: CallId, ev: domain::CallSignal, cx: &mut Context<Self>) {
        if self.call_id != Some(call) {
            return;
        }
        match ev {
            domain::CallSignal::Role { user, role, .. } => {
                if self.state.self_user.as_ref().is_some_and(|me| me.0 == user) {
                    self.role_changed(role, cx);
                }
            }
            other => self.webinar_signal(other, cx),
        }
    }

    /// The server gave the user `role` in the webinar. On stage they start
    /// muted with the camera off; in the audience they send nothing.
    fn role_changed(&mut self, role: domain::CallRole, cx: &mut Context<Self>) {
        let Some(was) = self.call_role else {
            return;
        };
        if was == role {
            return;
        }
        self.call_role = Some(role);
        if was.on_stage() != role.on_stage() {
            self.on_stage_note = role.on_stage();
            if let CallState::InCall { mic, camera, .. } = &mut self.call {
                (*mic, *camera) = (false, false);
            }
        }
        if role != domain::CallRole::Host {
            self.guest_link = crate::call::GuestLink::Idle;
            self.guest_secret = None;
        }
        self.webinar_role_changed();
        if let Some(p) = &self.port {
            p.set_role(role);
        }
        cx.notify();
    }

    /// The user's role in the webinar they are in; `None` in a meeting.
    pub fn call_role(&self) -> Option<domain::CallRole> {
        self.call_role
    }

    /// The user is in a webinar's audience: no microphone and no camera.
    pub(super) fn in_audience(&self) -> bool {
        self.call_role.is_some_and(|r| !r.on_stage())
    }

    /// The line of the call bar about the user's part in a webinar: in the
    /// audience while they are, on stage until they close it.
    pub fn role_note(&self, say: &dyn Fn(&str) -> String) -> Option<components::CallRoleNote> {
        if !matches!(self.call, CallState::InCall { .. }) {
            return None;
        }
        if self.in_audience() {
            return Some(components::CallRoleNote {
                text: say("webinar-in-audience").into(),
                close: None,
            });
        }
        self.on_stage_note.then(|| components::CallRoleNote {
            text: say("webinar-on-stage").into(),
            close: Some(say("call-dismiss").into()),
        })
    }

    pub fn close_role_note(&mut self, cx: &mut Context<Self>) {
        if std::mem::take(&mut self.on_stage_note) {
            cx.notify();
        }
    }

    /// What the call port reports about `call`.
    pub(crate) fn call_reported(
        &mut self,
        call: CallId,
        report: CallReport,
        cx: &mut Context<Self>,
    ) {
        if self.call_id != Some(call) {
            return;
        }
        let Some(c) = self.call.active().cloned() else {
            return;
        };
        match report {
            CallReport::Connected => {
                if matches!(self.call, CallState::Joining { .. }) {
                    self.call = CallState::InCall {
                        conversation: c,
                        since: components::now(cx).as_second(),
                        // Brought on stage while connecting: still muted.
                        mic: !self.in_audience() && !self.on_stage_note,
                        camera: false,
                    };
                    cx.notify();
                }
            }
            // The module ended it, but its mic, camera and stage live until the
            // port lets go: it is told too (teardown is idempotent).
            CallReport::Ended => self.finish_call(true, cx),
            CallReport::Video(tiles) => self.set_video(tiles, cx),
            CallReport::Role(role) => self.role_changed(role, cx),
            CallReport::Media { mic, camera } => {
                if let CallState::InCall {
                    mic: m, camera: c, ..
                } = &mut self.call
                    && (*m, *c) != (mic, camera)
                {
                    (*m, *c) = (mic, camera);
                    cx.notify();
                }
            }
            // The in-page call cannot run here: the provider's own live_call page,
            // if it has one, else the call fails like any other.
            CallReport::Unavailable => {
                match crate::call_bridge::fallback(self.provider.live_call_url(&c)) {
                    crate::call_bridge::Fallback::Tab(url) => {
                        log::debug!("the call module is unavailable: opening the live call page");
                        cx.open_url(&url);
                        // The port never ran the call: only the provider is told.
                        self.finish_call(false, cx);
                    }
                    crate::call_bridge::Fallback::Failed => {
                        self.call_reported(call, CallReport::Failed(String::new()), cx)
                    }
                }
            }
            CallReport::Failed(_) => {
                // The text is the port's own; it is not logged here.
                log::warn!("the call failed");
                let interrupted = matches!(self.call, CallState::InCall { .. });
                // The failed module is torn down now, not when the failure is
                // dismissed: the mic, camera and stage must not outlive it.
                self.forget_call();
                self.tell_provider_left(&c, cx);
                self.call = CallState::Failed {
                    conversation: c,
                    interrupted,
                };
                cx.notify();
            }
        }
    }

    /// The tiles on the call's stage: the shell reserves a row for them and
    /// the page is told what to call each one.
    fn set_video(&mut self, tiles: Vec<VideoTile>, cx: &mut Context<Self>) {
        if tiles == self.call_video {
            return;
        }
        self.call_video = tiles;
        if self.call_video.is_empty() {
            self.stage_rect = None;
            if let Some(p) = &self.port {
                p.place_stage(None);
            }
        } else if let Some(p) = &self.port {
            let l = i18n::gpui::localizer(cx);
            let say = |id: &str| l.text(&i18n::LocalizedText::new("web", id)).into_owned();
            let labels: Vec<(String, String)> = self
                .call_video
                .iter()
                .map(|t| {
                    let name = t.user.as_deref().and_then(|u| {
                        self.state
                            .members
                            .get(&UserId(u.into()))
                            .and_then(components::best_name)
                    });
                    let label = match (t.id.as_str(), name) {
                        ("self", _) => say("call-camera-self"),
                        (_, Some(n)) => l
                            .text(
                                &i18n::LocalizedText::new("web", "call-camera-of")
                                    .with("name", n.to_string()),
                            )
                            .into_owned(),
                        _ => say("call-camera-peer"),
                    };
                    (t.id.clone(), label)
                })
                .collect();
            p.describe_stage(&say("call-stage"), &labels);
        }
        cx.notify();
    }

    /// The tiles on the call's stage.
    pub fn call_video(&self) -> &[VideoTile] {
        &self.call_video
    }

    /// The shell reserved `rect` for the video: the page puts it there. Told
    /// once per change, from painting, so it does not redraw anything.
    pub fn place_stage(&mut self, rect: StageRect) {
        if self.call_video.is_empty() || self.stage_rect == Some(rect) {
            return;
        }
        self.stage_rect = Some(rect);
        if let Some(p) = &self.port {
            p.place_stage(Some(rect));
        }
    }

    /// The shell shows no row for the video (the pane closed mid-call): the
    /// page takes the stage back, once. Opening a conversation places it again.
    pub fn clear_stage(&mut self) {
        if self.stage_rect.take().is_some()
            && let Some(p) = &self.port
        {
            p.place_stage(None);
        }
    }

    fn tell_provider_left(&self, c: &ConversationId, cx: &mut Context<Self>) {
        let (p, c) = (self.provider.clone(), c.clone());
        cx.spawn(async move |_, _| {
            if let Err(e) = p.leave_live_call(&c).await {
                log::debug!("leave live call failed: {e}");
            }
        })
        .detach();
    }

    /// The conversation of the call, while the port holds one for it.
    fn held_conversation(&self) -> Option<&ConversationId> {
        match &self.call {
            CallState::Joining { conversation }
            | CallState::InCall { conversation, .. }
            | CallState::Failed { conversation, .. } => Some(conversation),
            _ => None,
        }
    }

    /// Lets the port go of a call it was handed, once.
    pub(super) fn forget_call(&mut self) {
        if self.handed
            && let (Some(port), Some(c)) = (&self.port, self.held_conversation())
        {
            port.leave(c);
        }
        self.handed = false;
        self.call_id = None;
        self.joined_live_call = None;
        self.call_remote = None;
        self.guest_link = crate::call::GuestLink::Idle;
        self.guest_secret = None;
        self.call_role = None;
        self.on_stage_note = false;
        self.call_signals = None;
        self.webinar = Default::default();
        self.call_video.clear();
        self.stage_rect = None;
    }

    /// The call is over on the port's side or its live_call ended: tells the
    /// provider (and the port, unless it ended the call itself) and goes idle.
    pub(super) fn finish_call(&mut self, tell_port: bool, cx: &mut Context<Self>) {
        if let Some(c) = self.call.active().cloned() {
            if !tell_port {
                self.handed = false;
            }
            self.forget_call();
            self.tell_provider_left(&c, cx);
        }
        self.call = CallState::Idle;
        cx.notify();
    }

    /// Leaves the call (or dismisses a failed one): tells the port, if it was
    /// handed the call, and the provider.
    pub fn leave_call(&mut self, cx: &mut Context<Self>) {
        match self.call.clone() {
            CallState::Joining { conversation } | CallState::InCall { conversation, .. } => {
                self.forget_call();
                self.tell_provider_left(&conversation, cx);
            }
            CallState::Failed { .. } => self.forget_call(),
            _ => return,
        }
        self.call = CallState::Idle;
        cx.notify();
    }

    /// Sign-out: the port lets go of the call now; the returned future tells
    /// the provider and is awaited before the tokens go (it ends with the
    /// request's own timeout). Dropping the session alone only frees the port.
    pub fn teardown(&mut self, cx: &mut Context<Self>) -> futures::future::BoxFuture<'static, ()> {
        let left = self.call.active().cloned();
        // What was typed stays with this sign-in only.
        self.thread_drafts.clear();
        self.recent_emoji.clear();
        self.drop_all_staged();
        self.leave_call_quietly(cx);
        let p = self.provider.clone();
        let wiped = self.forget_kept();
        async move {
            if let Some(c) = left
                && let Err(e) = p.leave_live_call(&c).await
            {
                log::debug!("leave live call failed: {e}");
            }
            // The kept outbox and drafts belong to the account that leaves.
            let _ = wiped.await;
        }
        .boxed()
    }

    /// The server ended the session: its tokens are dead, so only the port is
    /// told (the provider is not). What the store kept is closed and wiped as at
    /// sign-out; the returned future settles once it is.
    pub fn session_gone(
        &mut self,
        cx: &mut Context<Self>,
    ) -> futures::future::BoxFuture<'static, ()> {
        self.thread_drafts.clear();
        self.recent_emoji.clear();
        self.drop_all_staged();
        self.leave_call_quietly(cx);
        let wiped = self.forget_kept();
        async move {
            let _ = wiped.await;
        }
        .boxed()
    }

    fn leave_call_quietly(&mut self, cx: &mut Context<Self>) {
        self.forget_call();
        self.call = CallState::Idle;
        self.ring_timer = None;
        cx.notify();
    }

    /// Joins the live_call or answers the ring of `c`.
    pub fn join(&mut self, c: ConversationId, cx: &mut Context<Self>) {
        self.apply(Input::JoinLiveCall(c), cx);
    }

    /// Declines the ring.
    pub fn decline_ring(&mut self, cx: &mut Context<Self>) {
        self.apply(Input::DeclineRing, cx);
    }

    pub fn toggle_mic(&mut self, cx: &mut Context<Self>) {
        if self.in_audience() {
            return;
        }
        if let CallState::InCall { mic, .. } = &mut self.call {
            *mic = !*mic;
            if let Some(p) = &self.port {
                p.set_mic(*mic);
            }
            cx.notify();
        }
    }

    pub fn toggle_camera(&mut self, cx: &mut Context<Self>) {
        if self.in_audience() {
            return;
        }
        if let CallState::InCall { camera, .. } = &mut self.call {
            *camera = !*camera;
            if let Some(p) = &self.port {
                p.set_camera(*camera);
            }
            cx.notify();
        }
    }

    /// Where the user's call is: ringing, joining, in a call, failed or idle.
    pub fn call_state(&self) -> CallState {
        match (&self.call, &self.state.ring) {
            (CallState::Idle, Some(r)) => CallState::Ringing {
                conversation: r.conversation.clone(),
            },
            _ => self.call.clone(),
        }
    }

    /// Where the guest link of the call is.
    pub fn guest_link(&self) -> crate::call::GuestLink {
        self.guest_link
    }

    /// A webinar can be started in `c`: the provider has them, the call
    /// module is installed, `c` is a channel with no call running and the
    /// user is in no call.
    pub fn can_start_webinar(&self, c: &ConversationId) -> bool {
        self.caps.call_webinars
            && self.call.active().is_none()
            && self.state.ring.is_none()
            && !self.state.live_calls.contains_key(c)
            && self.state.conversations.get(c).is_some_and(|c| {
                matches!(
                    c.kind,
                    domain::ConversationKind::Channel | domain::ConversationKind::PrivateChannel
                )
            })
    }

    /// Starts a webinar in `c` and joins it as its host.
    pub fn start_webinar(&mut self, c: ConversationId, cx: &mut Context<Self>) {
        if self.can_start_webinar(&c) {
            self.open_call(c, true, cx);
        }
    }

    /// A guest link can be made for the call the user is in: the provider
    /// has them, the call runs and the user may invite (a webinar's host, or
    /// anyone in a meeting).
    pub fn can_share_guest_link(&self) -> bool {
        self.caps.call_guests
            // In a webinar only the host makes guest links.
            && self.call_role.is_none_or(|r| r == domain::CallRole::Host)
            && self.call_remote.is_some()
            && matches!(self.call, CallState::InCall { .. })
    }

    /// The made guest link is held in memory (tests).
    pub fn holds_guest_link(&self) -> bool {
        self.guest_secret.is_some()
    }

    /// Asks the provider for a guest link of the call and holds it for the
    /// copy click: the browser only writes the clipboard inside a click, not
    /// after a network wait. One request at a time.
    pub fn create_guest_link(&mut self, cx: &mut Context<Self>) {
        use crate::call::GuestLink;
        if !self.can_share_guest_link()
            || matches!(self.guest_link, GuestLink::Creating)
            || self.guest_secret.is_some()
        {
            return;
        }
        let (Some(c), Some(call), id) = (
            self.call.active().cloned(),
            self.call_remote.clone(),
            self.call_id,
        ) else {
            return;
        };
        self.guest_link = GuestLink::Creating;
        cx.notify();
        let p = self.provider.clone();
        cx.spawn(async move |this, cx| {
            let r = p.call_guest_link(&c, &call).await;
            this.update(cx, |s, cx| {
                // The call ended or changed meanwhile: the link is not wanted.
                if s.call_id != id || s.call_remote.as_deref() != Some(&*call) {
                    return;
                }
                s.guest_link = match r {
                    Ok(url) => {
                        s.guest_secret = Some(domain::SecretText::new(url));
                        GuestLink::Ready
                    }
                    Err(e) => {
                        log::debug!("the guest link was refused: {e}");
                        log::warn!("the guest link was refused");
                        GuestLink::Failed
                    }
                };
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Copies the held guest link to the clipboard. Synchronous, so it runs
    /// inside the click that asked for it.
    pub fn copy_guest_link(&mut self, cx: &mut Context<Self>) {
        use crate::call::GuestLink;
        if let Some(link) = &self.guest_secret
            && matches!(self.guest_link, GuestLink::Ready | GuestLink::Copied)
        {
            cx.write_to_clipboard(gpui::ClipboardItem::new_string(link.expose().to_string()));
            self.guest_link = GuestLink::Copied;
            cx.notify();
        }
    }

    /// The guest link button's press: copies a made link, else makes one.
    pub fn press_guest_link(&mut self, cx: &mut Context<Self>) {
        if self.guest_secret.is_some() {
            self.copy_guest_link(cx);
        } else {
            self.create_guest_link(cx);
        }
    }

    /// The guest link button for the call bar of `c`: only in the
    /// conversation of the call.
    pub fn guest_link_control(
        &self,
        c: &ConversationId,
        say: &dyn Fn(&str) -> String,
    ) -> Option<components::GuestLinkControl> {
        use crate::call::GuestLink;
        if !self.can_share_guest_link() || self.call.active() != Some(c) {
            return None;
        }
        let (label, note, failed) = match self.guest_link {
            GuestLink::Idle => ("guest-link-create", None, false),
            GuestLink::Creating => ("guest-link-create", Some("guest-link-creating"), false),
            GuestLink::Ready => ("guest-link", Some("guest-link-ready"), false),
            GuestLink::Copied => ("guest-link", Some("guest-link-copied"), false),
            GuestLink::Failed => ("guest-link-create", Some("guest-link-failed"), true),
        };
        Some(components::GuestLinkControl {
            label: say(label).into(),
            enabled: self.guest_link != GuestLink::Creating,
            note: note.map(|k| components::GuestLinkNote {
                text: say(k).into(),
                failed,
            }),
        })
    }

    /// A call port is installed.
    pub fn has_port(&self) -> bool {
        self.port.is_some()
    }

    /// The ring's deadline timer is armed (tests).
    pub fn ring_timer_armed(&self) -> bool {
        self.ring_timer.is_some()
    }

    /// The caller of the ring, by name.
    pub fn ring_caller(&self) -> Option<SharedString> {
        let r = self.state.ring.as_ref()?;
        let name = self
            .state
            .members
            .get(&r.from)
            .and_then(components::sidebar::best_name)
            .map(|n| n.to_string())
            .unwrap_or_else(|| r.from.0.to_string());
        Some(name.into())
    }

    /// The call bar's content while a call is joining or running.
    pub fn call_bar_model(&self) -> Option<components::CallBarModel> {
        use components::{CallBarPhase, MediaState};
        let (c, phase, started, mic, camera) = match &self.call {
            CallState::Joining { conversation } => (
                conversation,
                CallBarPhase::Loading,
                None,
                MediaState::Unsupported,
                MediaState::Unsupported,
            ),
            CallState::InCall {
                conversation,
                since,
                mic,
                camera,
            } => (
                conversation,
                CallBarPhase::Live,
                Some(*since),
                if self.in_audience() {
                    MediaState::Unavailable
                } else if *mic {
                    MediaState::Active
                } else {
                    MediaState::Muted
                },
                if *camera {
                    MediaState::Active
                } else {
                    MediaState::Inactive
                },
            ),
            _ => return None,
        };
        let conv = self.state.conversations.get(c);
        Some(components::CallBarModel {
            title: conv.map(|c| c.name.to_string()).unwrap_or_default().into(),
            phase,
            mic,
            camera,
            participants: self
                .state
                .live_calls
                .get(c)
                .map_or(1, |h| h.participants.len().max(1) as u32),
            load_slow: false,
            screen_share_unavailable: false,
            show_window: false,
            people: Vec::new(),
            devices: None,
            video: Some(components::VideoControls {
                camera: if self.in_audience() {
                    components::VideoControl::Unavailable
                } else if matches!(&self.call, CallState::InCall { camera: true, .. }) {
                    components::VideoControl::On
                } else {
                    components::VideoControl::Off
                },
                screen: components::VideoControl::Unavailable,
                latest: None,
            }),
            started,
            channel: conv.is_some_and(|c| c.kind == domain::ConversationKind::Channel),
            in_window: false,
            mic_lost: None,
            speaker_lost: None,
        })
    }
}
