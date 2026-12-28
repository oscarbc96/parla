//! The call surfaces of the window: bar, ring banner, failure note, video room.

use super::*;
use components::{AttendeePanel, AttendeePanelEvent};
use gpui::{App, Focusable as _, SharedString};

impl Shell {
    pub(super) fn focus_call_bar(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some((bar, _)) = &self.call_bar {
            let handle = bar.read(cx).focus_handle().clone();
            window.focus(&handle, cx);
        }
    }

    /// Keeps the call bar in step with the session's call: made when a call
    /// starts, updated while it runs, dropped when it ends.
    pub(super) fn sync_call_bar(&mut self, cx: &mut Context<Self>) {
        let model = self.session.read(cx).call_bar_model();
        let l = i18n::gpui::localizer(cx);
        let say = |id: &str| l.text(&i18n::LocalizedText::new("web", id)).into_owned();
        // The guest link shows only in the conversation of the call.
        let link = self.pane.as_ref().and_then(|p| {
            self.session
                .read(cx)
                .guest_link_control(&p.conversation, &say)
        });
        let role = self.session.read(cx).role_note(&say);
        let webinar = self.webinar_buttons(cx);
        match (model, &self.call_bar) {
            (Some(m), Some((bar, _))) => bar.update(cx, |b, cx| {
                b.set_model(m, cx);
                b.set_guest_link(link, cx);
                b.set_role_note(role, cx);
                b.set_webinar(webinar, cx);
            }),
            (Some(m), None) => {
                let bar = cx.new(|cx| {
                    let mut b = CallBar::new(m, cx);
                    b.set_guest_link(link, cx);
                    b.set_role_note(role, cx);
                    b.set_webinar(webinar, cx);
                    b
                });
                let session = self.session.clone();
                let sub = cx.subscribe(&bar, move |_, _, ev: &CallBarEvent, cx| {
                    session.update(cx, |s, cx| match ev {
                        CallBarEvent::Leave => s.leave_call(cx),
                        CallBarEvent::ToggleMute => s.toggle_mic(cx),
                        CallBarEvent::ToggleCamera => s.toggle_camera(cx),
                        CallBarEvent::GuestLink => s.press_guest_link(cx),
                        CallBarEvent::CloseRoleNote => s.close_role_note(cx),
                        CallBarEvent::ToggleHand => s.toggle_hand(cx),
                        CallBarEvent::ToggleAttendees => s.toggle_attendees(cx),
                        CallBarEvent::LeaveStage => s.leave_stage(cx),
                        // No devices, window or screen share in the browser yet.
                        _ => {}
                    });
                });
                self.call_bar = Some((bar, sub));
                cx.notify();
            }
            (None, Some(_)) => {
                self.call_bar = None;
                cx.notify();
            }
            (None, None) => {}
        }
    }
}

impl Shell {
    /// The webinar's buttons for this person's part in it.
    fn webinar_buttons(&self, cx: &App) -> components::CallBarWebinar {
        let s = self.session.read(cx);
        let l = i18n::gpui::localizer(cx);
        let say = |id: &str| -> SharedString {
            l.text(&i18n::LocalizedText::new("web", id))
                .into_owned()
                .into()
        };
        let Some(role) = s.call_role() else {
            return Default::default();
        };
        if !matches!(s.call_state(), CallState::InCall { .. }) {
            return Default::default();
        }
        let failed = s.webinar_failure().map(say);
        if role == domain::CallRole::Attendee {
            let up = s.hand_raised();
            let label = say(if up {
                "webinar-hand-raised"
            } else {
                "webinar-raise-hand"
            });
            return components::CallBarWebinar {
                hand: Some((label, up)),
                failed,
                ..Default::default()
            };
        }
        let label = match s.hands_raised() {
            0 => say("webinar-attendees"),
            n => l
                .text(&i18n::LocalizedText::new("web", "webinar-attendees-hands").with("count", n))
                .into_owned()
                .into(),
        };
        components::CallBarWebinar {
            attendees: Some((label, s.attendees_open())),
            leave_stage: (role == domain::CallRole::Panelist).then(|| say("webinar-leave-stage")),
            failed,
            ..Default::default()
        }
    }

    /// The incoming ring, from the session's state: who calls, Join, Decline.
    pub(super) fn ring_banner(&self, cx: &mut Context<Self>) -> Option<gpui::AnyElement> {
        let caller = {
            let s = self.session.read(cx);
            if s.call_state()
                != (CallState::Ringing {
                    conversation: s.state().ring.as_ref()?.conversation.clone(),
                })
            {
                return None;
            }
            s.ring_caller()?
        };
        let conversation = self
            .session
            .read(cx)
            .state()
            .ring
            .as_ref()?
            .conversation
            .clone();
        let (join, decline) = (self.session.clone(), self.session.clone());
        let banner = ring_banner(
            &RingBannerData { caller },
            move |_, _, cx| {
                let c = conversation.clone();
                join.update(cx, |s, cx| s.join(c, cx));
            },
            move |_, _, cx| decline.update(cx, |s, cx| s.decline_ring(cx)),
            cx,
        );
        Some(
            div()
                .flex_none()
                .px(themes::metrics::SPACE_5)
                .py(themes::metrics::SPACE_3)
                .child(banner)
                .into_any_element(),
        )
    }

    /// The call bar while in a call, or the note of a call that failed.
    pub(super) fn call_row(
        &self,
        say: &impl Fn(&str) -> String,
        cx: &mut Context<Self>,
    ) -> Option<gpui::AnyElement> {
        let colors = *cx.theme().colors();
        if let Some((bar, _)) = &self.call_bar {
            return Some(
                div()
                    .flex_none()
                    .px(themes::metrics::SPACE_5)
                    .py(themes::metrics::SPACE_3)
                    .child(bar.clone())
                    .into_any_element(),
            );
        }
        let CallState::Failed { interrupted, .. } = self.session.read(cx).call_state() else {
            return None;
        };
        let session = self.session.clone();
        Some(
            div()
                .debug_selector(|| "call-failed".to_string())
                .flex()
                .flex_none()
                .items_center()
                .gap(themes::metrics::SPACE_5)
                .px(themes::metrics::SPACE_5)
                .py(themes::metrics::SPACE_3)
                .text_size(themes::metrics::font_size_sm())
                .text_color(colors.text)
                .child(div().flex_1().child(say(if interrupted {
                    "call-interrupted"
                } else {
                    "call-failed"
                })))
                .child(
                    button(
                        "call-dismiss",
                        say("call-dismiss"),
                        ButtonKind::Secondary,
                        true,
                        &colors,
                    )
                    .debug_selector(|| "call-dismiss".to_string())
                    .on_click(move |_, _, cx| session.update(cx, |s, cx| s.leave_call(cx))),
                )
                .into_any_element(),
        )
    }
}

impl Shell {
    /// The room for the call's video between the timeline and the composer,
    /// only while there is video. The page draws the video there, so the app
    /// tells it where the room is (from painting, once per change) and the
    /// video never covers text. Below the narrow width the tiles are one
    /// smaller strip.
    pub(super) fn video_row(
        &self,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<gpui::AnyElement> {
        use themes::metrics as m;
        if self.session.read(cx).call_video().is_empty() {
            return None;
        }
        let tile = if window.viewport_size().width < m::LAYOUT_VIDEO_NARROW_WIDTH {
            m::LAYOUT_VIDEO_STRIP_HEIGHT
        } else {
            m::LAYOUT_VIDEO_TILE
        };
        let session = self.session.clone();
        let slot = gpui::canvas(
            move |b, _, cx| {
                let rect = StageRect {
                    x: f32::from(b.origin.x),
                    y: f32::from(b.origin.y),
                    width: f32::from(b.size.width),
                    height: f32::from(b.size.height),
                };
                session.update(cx, |s, _| s.place_stage(rect));
            },
            |_, _, _, _| {},
        )
        .size_full();
        Some(
            div()
                .debug_selector(|| "call-stage-row".to_string())
                .flex_none()
                .w_full()
                .h(tile + m::SPACE_4 * 2.0)
                .p(m::SPACE_4)
                .child(
                    div()
                        .debug_selector(|| "call-stage-slot".to_string())
                        .size_full()
                        .child(slot),
                )
                .into_any_element(),
        )
    }
}

/// The attendee list in the side slot.
pub(super) struct AttendeePane {
    panel: Entity<AttendeePanel>,
    _sub: Subscription,
    _lost: Subscription,
}

impl Shell {
    /// The attendee list's panel, while it is open.
    pub fn attendee_panel(&self) -> Option<&Entity<AttendeePanel>> {
        self.attendees.as_ref().map(|a| &a.panel)
    }

    /// Keeps the panel in step with the session: opened by the bar's button,
    /// updated as the webinar changes, dropped when it may no longer show.
    pub(super) fn sync_attendees(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let l = i18n::gpui::localizer(cx);
        let say = |id: &str| -> SharedString {
            l.text(&i18n::LocalizedText::new("web", id))
                .into_owned()
                .into()
        };
        let s = self.session.read(cx);
        let link = s.can_share_guest_link().then(|| {
            say(match s.guest_link() {
                crate::call::GuestLink::Copied => "guest-link-copied",
                crate::call::GuestLink::Ready => "guest-link",
                _ => "guest-link-create",
            })
        });
        let model = s.attendee_model(link);
        match (model, &self.attendees) {
            (Some(m), Some(a)) => a.panel.update(cx, |p, cx| p.set_model(m, cx)),
            (Some(m), None) => self.open_attendee_panel(m, window, cx),
            (None, Some(_)) => {
                self.close_attendee_panel(window, cx);
            }
            (None, None) => {}
        }
    }

    fn open_attendee_panel(
        &mut self,
        model: components::AttendeePanelModel,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // The side slot holds one panel.
        self.drop_thread(cx);
        self.drop_search(cx);
        let panel = cx.new(|cx| AttendeePanel::new(model, cx));
        let sub = cx.subscribe_in(
            &panel,
            window,
            |this, _, ev: &AttendeePanelEvent, window, cx| {
                use AttendeePanelEvent as E;
                if *ev == E::Close {
                    this.close_attendee_panel(window, cx);
                    return;
                }
                this.session.update(cx, |s, cx| match ev {
                    E::Invite(u) => {
                        s.set_person_role(u.to_string(), domain::CallRole::Panelist, cx)
                    }
                    E::MakeHost(u) => s.set_person_role(u.to_string(), domain::CallRole::Host, cx),
                    E::ToAudience(u) => {
                        s.set_person_role(u.to_string(), domain::CallRole::Attendee, cx)
                    }
                    E::Remove(u) => s.remove_person(u.to_string(), cx),
                    E::CopyLink => s.press_guest_link(cx),
                    E::Close => {}
                });
            },
        );
        let focus = panel.read(cx).focus_handle(cx);
        self.side = Some(panel.clone().into());
        // An action or a reread may remove the focused button: the panel takes
        // the keyboard, so its keys and the shell's go on working.
        let lost = cx.on_focus_lost(window, |this, window, cx| {
            let Some(a) = &this.attendees else { return };
            let panel = a.panel.focus_handle(cx);
            if window.focus_lost_restore_target(cx).as_ref() == Some(&panel) {
                window.focus(&panel, cx);
            }
        });
        self.attendees = Some(AttendeePane {
            panel,
            _sub: sub,
            _lost: lost,
        });
        window.focus(&focus, cx);
        cx.notify();
    }

    /// Takes the panel down without touching the keyboard; false where none
    /// was open.
    pub(super) fn drop_attendees(&mut self, cx: &mut Context<Self>) -> bool {
        if self.attendees.take().is_none() {
            return false;
        }
        self.side = None;
        self.session.update(cx, |s, cx| s.close_attendees(cx));
        cx.notify();
        true
    }

    /// Closes the list. The keyboard moves only if the list had it, and never
    /// from under a dialog.
    pub(super) fn close_attendee_panel(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let had = self
            .attendee_panel()
            .is_some_and(|p| p.focus_handle(cx).contains_focused(window, cx));
        if !self.drop_attendees(cx) {
            return false;
        }
        if had && self.overlay.is_none() && self.settings.is_none() {
            self.focus_pane(window, cx);
        }
        true
    }
}
