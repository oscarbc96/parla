//! The running call's video stage: the tiles the call manager lists, painted
//! from the call's frame slots. One view sits under the call bar in the main
//! window; another fills the call window. Only the one being shown marks tiles
//! visible and reads the slots ([`VideoFrames::subscribe`] has one receiver),
//! so a tile that is behind the call window costs the video threads nothing.
//!
//! Its own entity, so a frame repaints this view only, never the shell. It
//! wakes on the slots' coalesced wake-up (no timer), takes the newest frame
//! of each tile it shows and turns the frame's buffer into the tile's image
//! without a copy; the image it replaces leaves the sprite atlas on the next
//! paint. It marks the tiles it shows in the slots, so a tile past the grid
//! (or a call with no stage) costs the video threads no conversion.

use std::collections::HashMap;
use std::sync::Arc;

use calls::frames::{TileKey, VideoFrames};
use components::{
    FrameImage, LayoutToggle, ScreenFit, ScreenViewer, ScreenViewerEvent, StageLayout,
    VideoStageContent, VideoStageModel, video_stage_full,
};
use futures::StreamExt as _;
use gpui::{
    App, Context, IntoElement, Render, RenderImage, SharedString, Subscription, Task, Window, div,
};

use crate::call_manager::{CallManagerHandle, StageGestures, VideoPlace};

pub struct CallVideoView {
    /// The prepared tiles and labels; rebuilt when the call changes, never in
    /// `render`.
    content: VideoStageContent,
    /// The tiles painted now and the slot each reads.
    shown: Vec<(SharedString, TileKey)>,
    images: HashMap<TileKey, FrameImage>,
    /// Painted images replaced since the last paint, to drop from the atlas:
    /// at most the tiles of that paint.
    retired: Vec<Arc<RenderImage>>,
    frames: Option<Arc<VideoFrames>>,
    _wake: Option<Task<()>>,
    /// The one-shot to the moment the first reaction on screen leaves; armed
    /// only while one is shown, dropped (cancelled) when none remain.
    _expiry: Option<Task<()>>,
    _manager: Option<Subscription>,
    /// Fills the call window instead of sitting under the call bar.
    fill: bool,
    /// Room under the stage besides the call bar (the pending row).
    bottom_room: gpui::Pixels,
    /// Where this stage is: it is active while the call's video is shown there.
    place: VideoPlace,
    /// How a shared screen is drawn (the viewer's Fit / Actual size).
    fit: ScreenFit,
    /// Runs the viewer's controls; made once, not per paint.
    on_viewer: ViewerHandler,
    /// The layout the call window shows now (for its Speaker / Grid switch).
    mode: StageLayout,
    /// Runs the switch; made once, not per paint.
    on_toggle: components::OnLayoutToggle,
}

type ViewerHandler = std::rc::Rc<dyn Fn(ScreenViewerEvent, &mut Window, &mut gpui::App)>;

impl CallVideoView {
    /// The stage under the call bar.
    pub fn new(cx: &mut Context<Self>) -> Self {
        Self::build(VideoPlace::Inline, true, cx)
    }

    /// The stage that fills the call window. It first syncs when the manager
    /// notifies it (the window is created inside a manager update).
    pub fn new_fill(cx: &mut Context<Self>) -> Self {
        Self::build(VideoPlace::Window, false, cx)
    }

    /// Room the call window keeps under the stage besides its bar, so the
    /// tiles fit above it.
    pub fn set_bottom_room(&mut self, room: gpui::Pixels, cx: &mut Context<Self>) {
        if self.bottom_room != room {
            self.bottom_room = room;
            cx.notify();
        }
    }

    /// The mini window's stage: the active speaker's camera alone.
    pub fn new_mini(cx: &mut Context<Self>) -> Self {
        Self::build(VideoPlace::Mini, false, cx)
    }

    fn build(place: VideoPlace, sync_now: bool, cx: &mut Context<Self>) -> Self {
        let fill = place != VideoPlace::Inline;
        let manager = cx
            .try_global::<CallManagerHandle>()
            .map(|h| h.0.clone())
            .map(|m| cx.observe(&m, |v: &mut Self, _, cx| v.sync(cx)));
        let mut v = Self {
            content: VideoStageContent::default(),
            shown: Vec::new(),
            images: HashMap::new(),
            retired: Vec::new(),
            frames: None,
            _wake: None,
            _expiry: None,
            _manager: manager,
            fill,
            bottom_room: gpui::px(0.0),
            place,
            fit: ScreenFit::Fit,
            mode: StageLayout::default(),
            on_toggle: std::rc::Rc::new(|_, cx| {
                crate::call_manager::CallManager::toggle_stage_layout(cx)
            }),
            on_viewer: {
                let this = cx.entity().downgrade();
                std::rc::Rc::new(move |e, window, cx| {
                    let _ = this.update(cx, |v, cx| v.viewer_event(e, window, cx));
                })
            },
        };
        cx.on_release(|v, cx| v.drop_images(cx)).detach();
        if sync_now {
            v.sync(cx);
        }
        v
    }

    /// How a shared screen is drawn now.
    pub fn fit(&self) -> ScreenFit {
        self.fit
    }

    /// The viewer's controls over a shared screen: Fit / Actual size here,
    /// Full screen toggles the call window's full screen.
    pub fn viewer_event(
        &mut self,
        e: ScreenViewerEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match e {
            ScreenViewerEvent::Fit(fit) => {
                if self.fit != fit {
                    self.fit = fit;
                    cx.notify();
                }
            }
            ScreenViewerEvent::FullScreen => {
                if self.place == VideoPlace::Window {
                    window.toggle_fullscreen();
                    cx.notify();
                }
            }
        }
    }

    /// Images held now (tests).
    pub fn images(&self) -> usize {
        self.images.len()
    }

    /// The image a tile holds now (tests).
    pub fn image(&self, key: &TileKey) -> Option<&Arc<RenderImage>> {
        self.images.get(key).map(FrameImage::image)
    }

    /// The tiles painted now, with the slot each reads (tests).
    pub fn shown(&self) -> &[(SharedString, TileKey)] {
        &self.shown
    }

    /// Images waiting for the next paint to leave the atlas (tests).
    pub fn retired(&self) -> usize {
        self.retired.len()
    }

    /// The call changed: the tiles, the slots they read, what is shown. Only
    /// one view is active: the inline one while the call window is closed,
    /// the window's while it is open.
    pub fn sync(&mut self, cx: &mut Context<Self>) {
        let active = cx
            .try_global::<CallManagerHandle>()
            .is_some_and(|h| h.0.read(cx).video_place() == self.place);
        if !active {
            self.deactivate(cx);
            return;
        }
        let fill = self.fill;
        let (model, frames, keys, gestures) = match cx.try_global::<CallManagerHandle>() {
            Some(h) => {
                let m = h.0.read(cx);
                let model = m.video_stage(cx);
                let mut model = if self.place == VideoPlace::Mini {
                    model.speaker_only()
                } else {
                    model
                };
                // Before visible_ids: the fill decides the layout, so the
                // frames asked for are the tiles this view paints.
                model.fill = fill;
                let keys: Vec<(SharedString, TileKey)> = model
                    .visible_ids()
                    .into_iter()
                    .filter_map(|id| m.tile_key(&id).map(|k| (id, k)))
                    .collect();
                let gestures = m.stage_gestures(&model, std::time::Instant::now(), cx);
                (model, m.frames(), keys, gestures)
            }
            None => (
                VideoStageModel {
                    fill,
                    ..VideoStageModel::default()
                },
                None,
                Vec::new(),
                StageGestures::default(),
            ),
        };
        self.mode = model.mode;
        let mut content = model.content(cx);
        content.set_gestures(
            |id| gestures.hands.iter().any(|h| h == id),
            |id| {
                gestures
                    .reactions
                    .iter()
                    .find(|(t, _)| t == id)
                    .map(|(_, c)| c.clone())
            },
            cx,
        );
        // The first reaction to leave repaints the tiles once; the next sync
        // arms the one after, and none shown means no timer at all.
        self._expiry = gestures.next_expiry.map(|wait| {
            cx.spawn(async move |this, cx| {
                cx.background_executor()
                    .timer(wait + std::time::Duration::from_millis(10))
                    .await;
                this.update(cx, |v, cx| {
                    v._expiry = None;
                    v.sync(cx);
                })
                .ok();
            })
        });
        let same = match (&self.frames, &frames) {
            (Some(a), Some(b)) => Arc::ptr_eq(a, b),
            (None, None) => true,
            _ => false,
        };
        if !same {
            // Another call (or none): start over.
            self.retired
                .extend(self.images.drain().filter_map(|(_, i)| i.retire()));
            self.shown.clear();
            self._wake = frames.as_ref().map(|f| {
                let mut rx = f.subscribe();
                cx.spawn(async move |this, cx| {
                    while rx.next().await.is_some() {
                        if this.update(cx, |v, cx| v.take_frames(cx)).is_err() {
                            break;
                        }
                    }
                })
            });
            self.frames = frames;
            self.drop_images(cx);
        }
        if let Some(f) = &self.frames {
            for (_, k) in &self.shown {
                if !keys.iter().any(|(_, n)| n == k) {
                    f.set_visible(k, false);
                    self.retired
                        .extend(self.images.remove(k).and_then(FrameImage::retire));
                }
            }
            // This view owns visibility now: anything else marked on these
            // slots (the other view's last tiles) is no longer shown.
            for k in f.visible() {
                if !keys.iter().any(|(_, n)| *n == k) {
                    f.set_visible(&k, false);
                }
            }
            for (_, k) in &keys {
                f.set_visible(k, true);
            }
        }
        let changed = self.shown != keys || self.content != content;
        self.shown = keys;
        self.content = content;
        if self.content.tiles.is_empty()
            && self.content.focus.is_none()
            && self.content.screen.is_none()
        {
            // Nothing left to paint: do not park textures for a paint that
            // may never happen.
            self.drop_images(cx);
        }
        if changed {
            cx.notify();
        }
    }

    /// Not the shown view: hand the slots to the other one without unmarking
    /// its tiles, and drop the receiver and the images.
    fn deactivate(&mut self, cx: &mut Context<Self>) {
        let had = self.frames.is_some() || !self.shown.is_empty() || !self.images.is_empty();
        // This view may not render again (the call ended, or the other view
        // took over), so its atlas textures go now, not on a paint.
        self.retired
            .extend(self.images.drain().filter_map(|(_, i)| i.retire()));
        self.drop_images(cx);
        self.shown.clear();
        self.frames = None;
        self._wake = None;
        self._expiry = None;
        if !self.content.tiles.is_empty()
            || self.content.focus.is_some()
            || self.content.screen.is_some()
        {
            self.content = VideoStageContent::default();
            self.content.fill = self.fill;
        }
        if had {
            cx.notify();
        }
    }

    /// Drops the images this view still holds from every window's atlas.
    fn drop_images(&mut self, cx: &mut App) {
        let images: Vec<_> = self
            .retired
            .drain(..)
            .chain(self.images.drain().filter_map(|(_, i)| i.retire()))
            .collect();
        for image in images {
            cx.drop_image(image, None);
        }
    }

    /// New frames arrived: the newest of each shown tile becomes its image.
    fn take_frames(&mut self, cx: &mut Context<Self>) {
        let Some(f) = self.frames.clone() else {
            return;
        };
        f.begin_read();
        let mut changed = false;
        for (_, k) in &self.shown {
            let Some(frame) = f.take(k) else {
                continue;
            };
            if let Some(image) = FrameImage::new(frame.width, frame.height, frame.bgra) {
                let old = self.images.insert(k.clone(), image);
                self.retired.extend(old.and_then(FrameImage::retire));
                changed = true;
            }
        }
        if changed {
            cx.notify();
        }
    }
}

impl Render for CallVideoView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        for old in self.retired.drain(..) {
            let _ = window.drop_image(old);
        }
        if self.content.tiles.is_empty()
            && self.content.focus.is_none()
            && self.content.screen.is_none()
        {
            return div().into_any_element();
        }
        let (shown, images) = (&self.shown, &self.images);
        let available = if self.place == VideoPlace::Mini {
            let viewport = window.viewport_size();
            gpui::size(
                viewport.width,
                viewport.height - themes::metrics::LAYOUT_CALL_MINI_BAR_HEIGHT,
            )
        } else if self.fill {
            let viewport = window.viewport_size();
            gpui::size(
                viewport.width,
                viewport.height
                    - themes::metrics::LAYOUT_MAC_TOP_INSET
                    - themes::metrics::LAYOUT_CALL_BAR_HEIGHT
                    - self.bottom_room,
            )
        } else {
            window.viewport_size()
        };
        // The mini window shows a camera only; elsewhere a shared screen gets
        // the viewer's controls, and Full screen in the call window.
        let viewer = (self.place != VideoPlace::Mini && self.content.screen.is_some()).then(|| {
            ScreenViewer {
                fit: self.fit,
                full_screen: (self.place == VideoPlace::Window).then(|| window.is_fullscreen()),
                on: self.on_viewer.clone(),
            }
        });
        // The call window's switch between the speaker view and the grid; a
        // shared screen is large in both, so it has nothing to switch.
        let toggle =
            (self.place == VideoPlace::Window && self.content.screen.is_none()).then(|| {
                LayoutToggle {
                    mode: self.mode,
                    on: self.on_toggle.clone(),
                }
            });
        video_stage_full(
            self.content.clone(),
            |id| {
                shown
                    .iter()
                    .find(|(i, _)| i == id)
                    .and_then(|(_, k)| images.get(k))
                    .map(|i| i.paint().clone())
            },
            available,
            viewer,
            toggle,
            cx,
        )
        .into_any_element()
    }
}
