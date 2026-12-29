//! The mini call window: the running call's active speaker in a small window
//! that floats above other apps, with Mute, the camera, Leave and Expand
//! (board CallWindows). Opened from the call window's Mini window or
//! `call::ShowMiniWindow` in place of the call window; Expand swaps them
//! back. The manager owns it and closes it with the call. Its stage drags it.

use components::{CallBarEvent, CallMini};
use gpui::{
    App, AppContext as _, Context, Entity, IntoElement, Render, Subscription, Window, div,
    prelude::*,
};

use crate::call_manager::{CallManager, CallManagerHandle};
use crate::call_video::CallVideoView;

pub struct CallMiniWindow {
    video: Entity<CallVideoView>,
    mini: Entity<CallMini>,
    _mini: Subscription,
    _manager: Option<Subscription>,
}

impl CallMiniWindow {
    /// Builds the window's view for the running call.
    pub fn new(cx: &mut App) -> Entity<Self> {
        let video = cx.new(CallVideoView::new_mini);
        let stage = video.clone().into();
        // Built inside a manager update: the first sync comes with its notify.
        let mini = cx.new(|_| CallMini::new(empty_model(), Some(stage)));
        cx.new(|cx| {
            let sub = cx.subscribe(&mini, |_, _, e: &CallBarEvent, cx| {
                CallManager::bar_event(e.clone(), cx);
            });
            let manager = cx
                .try_global::<CallManagerHandle>()
                .map(|h| h.0.clone())
                .map(|m| cx.observe(&m, |this: &mut Self, _, cx| this.sync(cx)));
            Self {
                video,
                mini,
                _mini: sub,
                _manager: manager,
            }
        })
    }

    /// The speaker's stage (tests).
    pub fn video(&self) -> &Entity<CallVideoView> {
        &self.video
    }

    /// The mini window's content view (tests).
    pub fn mini(&self) -> &Entity<CallMini> {
        &self.mini
    }

    /// The call changed: the view takes the new model; the stage syncs itself.
    fn sync(&mut self, cx: &mut Context<Self>) {
        let Some(handle) = cx.try_global::<CallManagerHandle>().map(|h| h.0.clone()) else {
            return;
        };
        let m = handle.read(cx);
        let Some(model) = m.call_window_model(cx) else {
            return;
        };
        let show_stage = !m.mini_stage_empty(cx);
        self.mini
            .update(cx, |v, cx| v.set_model(model, show_stage, cx));
    }
}

/// The model before the first sync (the window only opens with a call).
fn empty_model() -> components::CallBarModel {
    use components::{CallBarPhase, MediaState};
    components::CallBarModel {
        title: "".into(),
        phase: CallBarPhase::Loading,
        mic: MediaState::Inactive,
        camera: MediaState::Unsupported,
        participants: 0,
        load_slow: false,
        screen_share_unavailable: false,
        show_window: false,
        people: Vec::new(),
        devices: None,
        video: None,
        started: None,
        channel: false,
        in_window: true,
        mic_lost: None,
        speaker_lost: None,
    }
}

impl Render for CallMiniWindow {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        crate::titlebar::draggable(
            div()
                .size_full()
                .font_family(components::live_settings::ui_font(cx).0)
                .child(self.mini.clone()),
        )
    }
}
