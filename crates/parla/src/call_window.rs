//! The call window: a native call's video in a window of its own, with the
//! call's controls under it. The stage fills the window; when nobody shows a
//! camera a muted line says so. Opened and raised from the call bar's Show
//! window or `call::ToggleVideoWindow`; it closes with the call. The manager
//! owns it (one per app) and the inline stage under the bar gives it the frame
//! slots while it is open.

use components::{CallBar, CallBarEvent};
use gpui::{
    App, AppContext as _, Context, Entity, IntoElement, Render, Subscription, Window, div,
    prelude::*,
};
use themes::{ActiveTheme, metrics};

use crate::call_manager::{CallManager, CallManagerHandle};
use crate::call_video::CallVideoView;

pub struct CallWindow {
    video: Entity<CallVideoView>,
    bar: Entity<CallBar>,
    /// The stage has no tile: the window says so instead.
    empty: bool,
    /// How many times the window has rendered (a test hook: a frame or a
    /// speaking update repaints the stage or the bar, not this shell).
    renders: usize,
    _bar: Subscription,
    _manager: Option<Subscription>,
}

impl CallWindow {
    /// Builds the window's view for the running call.
    pub fn new(cx: &mut App) -> Entity<Self> {
        let video = cx.new(CallVideoView::new_fill);
        let bar = cx.new(|cx| CallBar::new(empty_model(), cx));
        cx.new(|cx| {
            let bar_sub = cx.subscribe(&bar, |_, _, e: &CallBarEvent, cx| {
                CallManager::bar_event(e.clone(), cx);
            });
            let manager = cx
                .try_global::<CallManagerHandle>()
                .map(|h| h.0.clone())
                .map(|m| cx.observe(&m, |this: &mut Self, _, cx| this.sync(cx)));
            Self {
                video,
                bar,
                empty: true,
                renders: 0,
                _bar: bar_sub,
                _manager: manager,
            }
        })
    }

    /// The stage that fills the window (tests).
    pub fn video(&self) -> &Entity<CallVideoView> {
        &self.video
    }

    /// How many times the window has rendered (tests).
    pub fn renders(&self) -> usize {
        self.renders
    }

    /// The call changed: the bar takes the new model, and the window repaints
    /// only when its own content changed (the stage is an entity of its own and
    /// repaints itself as frames arrive).
    pub fn sync(&mut self, cx: &mut Context<Self>) {
        let Some(handle) = cx.try_global::<CallManagerHandle>().map(|h| h.0.clone()) else {
            if !self.empty {
                self.empty = true;
                cx.notify();
            }
            return;
        };
        let m = handle.read(cx);
        let empty = m.video_stage_empty();
        let changed = empty != self.empty;
        self.empty = empty;
        if let Some(model) = m.call_window_model(cx) {
            self.bar.update(cx, |b, cx| b.set_model(model, cx));
        }
        if changed {
            cx.notify();
        }
    }
}

/// The bar's model before the first sync (the window only opens with a call).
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
    }
}

impl Render for CallWindow {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.renders += 1;
        let colors = *cx.theme().colors();
        let l = i18n::gpui::localizer(cx);
        let empty = self.empty;
        let area = div()
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .when(empty, |d| {
                d.items_center().justify_center().child(
                    div()
                        .debug_selector(|| "call-window-empty".to_string())
                        .text_size(metrics::FONT_SIZE_MD)
                        .text_color(colors.text_muted)
                        .child(t!(l, "call-window-empty").into_owned()),
                )
            })
            .children((!empty).then(|| self.video.clone()));
        let body = div()
            .flex()
            .flex_col()
            .size_full()
            .bg(colors.background)
            .text_color(colors.text)
            .child(area)
            .child(self.bar.clone());
        crate::titlebar::column(body)
    }
}
