//! The video of a call: a grid of camera tiles (each with the person's name
//! and a speaking mark; the self view among them), and the large view of a
//! shared screen with the cameras in a strip under it. A plain element over a
//! [`VideoStageContent`]; the host gives each tile's newest image, so the
//! stage repaints when a frame arrives and never on a timer.
//!
//! Only the tiles in [`VideoStageModel::layout`] are painted, and the host
//! asks for frames only for [`VideoStageModel::visible_ids`]: a tile past the
//! grid costs no conversion and no upload. The layout and the localised labels
//! are computed when the model changes, not on every paint.

use std::cell::Cell;
use std::rc::Rc;
use std::sync::Arc;

use gpui::{
    App, IntoElement, ObjectFit, Pixels, RenderImage, SharedString, Size, Styled as _, canvas, div,
    img, prelude::*, px,
};
use themes::{ActiveTheme, metrics, parla_tokens};

use crate::badge::initials_shared;
use crate::icon::{Icon, IconName};
use crate::message_row::avatar_sized_with;

/// Camera tiles the grid shows at most, the self view included.
pub const MAX_VIDEO_TILES: usize = 9;
/// Camera tiles under a shared screen.
pub const MAX_STRIP_TILES: usize = 4;

/// A camera tile's aspect ratio, width over height.
const VIDEO_ASPECT: f32 = 16.0 / 9.0;

/// One camera (or the shared screen).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VideoTileModel {
    /// The host's key for the tile's frames.
    pub id: SharedString,
    pub name: SharedString,
    pub speaking: bool,
    /// The self view.
    pub own: bool,
    /// The call reports the person's microphone muted: a badge on the tile.
    pub muted: bool,
    /// The person's camera (or the shared screen) streams: the host gives
    /// the tile frames. Without it the tile is an avatar and asks for none.
    pub camera: bool,
    /// The person's profile picture, for a tile without a camera (none: the
    /// initials).
    pub avatar: Option<domain::ImageRef>,
    /// The name the avatar's initials come from, when it is not the tile's
    /// (the self view is named "You"); none: the tile's name.
    pub face_name: Option<SharedString>,
}

/// How the cameras of a call window are laid out.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum StageLayout {
    /// The focused person large, the others in a strip below.
    #[default]
    Speaker,
    /// Everyone in an equal grid.
    Grid,
}

impl StageLayout {
    /// The other layout.
    pub fn toggled(self) -> Self {
        match self {
            Self::Speaker => Self::Grid,
            Self::Grid => Self::Speaker,
        }
    }
}

/// What the stage shows: the cameras in the call's order (the self view
/// last) and the shared screen, if any.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct VideoStageModel {
    pub cameras: Vec<VideoTileModel>,
    pub screen: Option<VideoTileModel>,
    /// The stage has a window of its own: it fills it, the screen takes the
    /// height left and the grid is centred.
    pub fill: bool,
    /// The tile id of the person the speaker view keeps large (sticky, kept
    /// by the host); none or unknown: a speaker, else the first other.
    pub focus: Option<SharedString>,
    /// Speaker view or grid; only a filled stage without a shared screen
    /// honours the speaker view.
    pub mode: StageLayout,
}

/// The stage as painted, for painting and tests.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VideoStageLayout {
    pub screen: Option<VideoTileModel>,
    /// The large tile of the speaker view; the `tiles` are then its strip.
    pub focus: Option<VideoTileModel>,
    pub tiles: Vec<VideoTileModel>,
    /// Cameras not shown.
    pub more: usize,
}

/// A tile ready to paint: its model and the localised name and accessible
/// label, computed when the model changes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VideoTileContent {
    pub id: SharedString,
    pub name: SharedString,
    pub speaking: bool,
    pub own: bool,
    pub muted: bool,
    /// The person's hand is up (a badge on the tile; set by
    /// [`VideoStageContent::set_gestures`]).
    pub hand: bool,
    /// A reaction on the tile, as the glyph to draw (set by
    /// [`VideoStageContent::set_gestures`]).
    pub reaction: Option<SharedString>,
    pub camera: bool,
    pub avatar: Option<domain::ImageRef>,
    /// The name's initials, for the avatar's fallback face.
    pub initials: SharedString,
    /// The accessible label ("Ada, speaking", "Ada, muted").
    pub label: SharedString,
}

/// The prepared stage: its tiles and labels, without painting.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct VideoStageContent {
    pub screen: Option<VideoTileContent>,
    /// The speaker view's large tile; `tiles` are then its strip.
    pub focus: Option<VideoTileContent>,
    pub tiles: Vec<VideoTileContent>,
    /// Cameras not shown.
    pub more: usize,
    /// "+3 more", for the tile after the shown ones.
    pub more_label: SharedString,
    /// The layout toggle's label: the layout it switches to.
    pub layout_label: SharedString,
    /// Fill the window (the call window).
    pub fill: bool,
}

/// The size of a camera grid that fits `width` by `height`: the column count
/// and the 16:9 tile size, with the token gap between tiles.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct VideoGrid {
    pub columns: usize,
    pub tile_width: Pixels,
    pub tile_height: Pixels,
}

/// A strip's horizontal fit: whether its tiles need a scroll.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct VideoStrip {
    pub overflows: bool,
}

/// The columns and tile size that show `count` 16:9 tiles in `width` by
/// `height`, leaving the token gap. It chooses the column count whose tiles
/// are largest, so a small window uses fewer, bigger tiles rather than many
/// cut ones. Empty when the space cannot hold a tile.
pub fn video_grid(count: usize, width: Pixels, height: Pixels) -> VideoGrid {
    let gap = f32::from(metrics::SPACE_3);
    let (width, height) = (f32::from(width), f32::from(height));
    let mut best = VideoGrid {
        columns: 1,
        tile_width: px(0.0),
        tile_height: px(0.0),
    };
    let mut best_area = 0.0;
    for columns in 1..=count.max(1) {
        let rows = count.max(1).div_ceil(columns);
        let cell_width = (width - gap * (columns.saturating_sub(1)) as f32) / columns as f32;
        let cell_height = (height - gap * (rows.saturating_sub(1)) as f32) / rows as f32;
        if cell_width <= 0.0 || cell_height <= 0.0 {
            continue;
        }
        let tile_width = cell_width.min(cell_height * VIDEO_ASPECT);
        let tile_height = tile_width / VIDEO_ASPECT;
        let area = tile_width * tile_height;
        if area > best_area {
            best_area = area;
            best = VideoGrid {
                columns,
                tile_width: px(tile_width),
                tile_height: px(tile_height),
            };
        }
    }
    best
}

/// Whether `count` strip tiles at their token size are wider than `width`.
pub fn video_strip(count: usize, width: Pixels) -> VideoStrip {
    let gap = f32::from(metrics::SPACE_3);
    let needed = count as f32 * f32::from(metrics::LAYOUT_VIDEO_STRIP_WIDTH)
        + gap * count.saturating_sub(1) as f32;
    VideoStrip {
        overflows: needed > f32::from(width),
    }
}

impl VideoStageModel {
    pub fn is_empty(&self) -> bool {
        self.cameras.is_empty() && self.screen.is_none()
    }

    /// The tiles shown: up to [`MAX_VIDEO_TILES`], or [`MAX_STRIP_TILES`]
    /// under a screen. Speakers come first among the others and the self
    /// view always shows, so a person talking is never past the cut.
    pub fn layout(&self) -> VideoStageLayout {
        if self.fill
            && self.mode == StageLayout::Speaker
            && self.screen.is_none()
            && let Some(focus) = self.focus_tile()
        {
            return self.speaker_layout(focus.clone());
        }
        let cap = if self.screen.is_some() {
            MAX_STRIP_TILES
        } else {
            MAX_VIDEO_TILES
        };
        let own = self.cameras.iter().find(|t| t.own);
        let room = cap.saturating_sub(usize::from(own.is_some()));
        let others = self.cameras.iter().filter(|t| !t.own);
        let mut tiles: Vec<VideoTileModel> = others
            .clone()
            .filter(|t| t.speaking)
            .chain(others.filter(|t| !t.speaking))
            .take(room)
            .cloned()
            .collect();
        // The call's order among the shown ones.
        tiles.sort_by_key(|t| self.cameras.iter().position(|c| c.id == t.id));
        tiles.extend(own.cloned());
        let more = self.cameras.len() - tiles.len();
        VideoStageLayout {
            screen: self.screen.clone(),
            focus: None,
            tiles,
            more,
        }
    }

    /// The person the speaker view keeps large: the focus while they are in
    /// the call, else the first other camera that speaks, else the first
    /// other camera; the self view only when nobody else is there.
    fn focus_tile(&self) -> Option<&VideoTileModel> {
        self.focus_other()
            .or_else(|| self.cameras.iter().find(|t| t.own))
    }

    fn focus_other(&self) -> Option<&VideoTileModel> {
        let others = || self.cameras.iter().filter(|t| !t.own);
        self.focus
            .as_ref()
            .and_then(|id| others().find(|t| &t.id == id))
            .or_else(|| others().find(|t| t.speaking))
            .or_else(|| others().next())
    }

    /// The speaker view: `focus` large, the rest in a strip capped like the
    /// screen's (speakers first, the self view always).
    fn speaker_layout(&self, focus: VideoTileModel) -> VideoStageLayout {
        let rest = || self.cameras.iter().filter(|t| t.id != focus.id);
        let own = rest().find(|t| t.own);
        let room = MAX_STRIP_TILES.saturating_sub(usize::from(own.is_some()));
        let others = || rest().filter(|t| !t.own);
        let mut tiles: Vec<VideoTileModel> = others()
            .filter(|t| t.speaking)
            .chain(others().filter(|t| !t.speaking))
            .take(room)
            .cloned()
            .collect();
        tiles.sort_by_key(|t| self.cameras.iter().position(|c| c.id == t.id));
        tiles.extend(own.cloned());
        let more = self.cameras.len() - 1 - tiles.len();
        VideoStageLayout {
            screen: None,
            focus: Some(focus),
            tiles,
            more,
        }
    }

    /// The focused person alone, for the mini call window (the same sticky
    /// focus as the call window): the focus, else the first other camera that
    /// speaks, else the first other camera; never the self view or a shared
    /// screen. Empty when nobody else is in the call (a person without a
    /// camera shows as an avatar tile).
    pub fn speaker_only(&self) -> Self {
        Self {
            cameras: self.focus_other().cloned().into_iter().collect(),
            screen: None,
            fill: true,
            focus: None,
            mode: StageLayout::Grid,
        }
    }

    /// The tiles that want frames: what [`layout`](Self::layout) paints,
    /// without the avatar tiles (no camera, nothing to convert or upload).
    pub fn visible_ids(&self) -> Vec<SharedString> {
        let l = self.layout();
        l.screen
            .iter()
            .chain(l.focus.iter())
            .chain(l.tiles.iter())
            .filter(|t| t.camera)
            .map(|t| t.id.clone())
            .collect()
    }

    /// The localised tiles and labels, computed once when the model changes.
    pub fn content(&self, cx: &App) -> VideoStageContent {
        let l = i18n::Translate::localizer(cx);
        let layout = self.layout();
        let tile = |t: &VideoTileModel| VideoTileContent {
            id: t.id.clone(),
            name: t.name.clone(),
            speaking: t.speaking,
            own: t.own,
            muted: t.muted,
            hand: false,
            reaction: None,
            camera: t.camera,
            avatar: t.avatar.clone(),
            initials: initials_shared(t.face_name.as_ref().unwrap_or(&t.name)),
            label: if t.speaking {
                t!(l, "call-video-speaking", name = t.name.to_string())
                    .into_owned()
                    .into()
            } else if t.muted {
                t!(l, "call-bar-person-muted", name = t.name.to_string())
                    .into_owned()
                    .into()
            } else {
                t.name.clone()
            },
        };
        VideoStageContent {
            screen: layout.screen.as_ref().map(|s| VideoTileContent {
                id: s.id.clone(),
                name: s.name.clone(),
                speaking: false,
                own: s.own,
                muted: false,
                hand: false,
                reaction: None,
                camera: s.camera,
                avatar: None,
                initials: SharedString::default(),
                label: if s.own {
                    t!(l, "share-pill", name = s.name.to_string())
                } else {
                    t!(l, "call-video-screen-of", name = s.name.to_string())
                }
                .into_owned()
                .into(),
            }),
            focus: layout.focus.as_ref().map(tile),
            tiles: layout.tiles.iter().map(tile).collect(),
            more: layout.more,
            more_label: t!(l, "call-video-more", count = layout.more)
                .into_owned()
                .into(),
            layout_label: match self.mode {
                StageLayout::Speaker => t!(l, "call-layout-grid"),
                StageLayout::Grid => t!(l, "call-layout-speaker"),
            }
            .into_owned()
            .into(),
            fill: self.fill,
        }
    }
}

impl VideoStageContent {
    /// Marks the camera tiles whose person has a hand up (`hand`, by tile id)
    /// and shows the reaction they sent (`reaction`, by tile id: a
    /// shortcode), and adds both to the tile's accessible label. The host
    /// calls it after [`VideoStageModel::content`], so the model stays free
    /// of what is on screen for a few seconds.
    pub fn set_gestures(
        &mut self,
        hand: impl Fn(&str) -> bool,
        reaction: impl Fn(&str) -> Option<SharedString>,
        cx: &App,
    ) {
        let l = i18n::Translate::localizer(cx);
        for t in self.focus.iter_mut().chain(self.tiles.iter_mut()) {
            let mut label = t.label.to_string();
            if hand(&t.id) {
                t.hand = true;
                label = format!("{label}, {}", t!(l, "call-video-hand-raised").into_owned());
            }
            if let Some(code) = reaction(&t.id) {
                let glyph = crate::call_reaction_glyph(&code)
                    .map(SharedString::from)
                    .unwrap_or_else(|| format!(":{code}:").into());
                label = format!(
                    "{label}, {}",
                    t!(l, "call-video-reacted", reaction = glyph.to_string()).into_owned()
                );
                t.reaction = Some(glyph);
            }
            if t.hand || t.reaction.is_some() {
                t.label = label.into();
            }
        }
    }
}

/// How a shared screen is drawn: whole in its view, or one image pixel per
/// point (cut at the view's edges).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ScreenFit {
    #[default]
    Fit,
    Actual,
}

/// Something the viewer of a shared screen asked for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ScreenViewerEvent {
    Fit(ScreenFit),
    /// The call window goes full screen, or back.
    FullScreen,
}

/// Runs a [`ScreenViewerEvent`].
pub type OnScreenViewer = Rc<dyn Fn(ScreenViewerEvent, &mut gpui::Window, &mut App)>;

/// The controls over someone else's shared screen (board ScreenShare, "When
/// someone else shares"): Fit or Actual size, and Full screen where the
/// stage fills a window.
#[derive(Clone)]
pub struct ScreenViewer {
    pub fit: ScreenFit,
    /// `Some(on)` offers Full screen (the call window); `None` leaves it out.
    pub full_screen: Option<bool>,
    pub on: OnScreenViewer,
}

/// Paints the prepared stage; `image` gives a tile's newest frame (none yet:
/// the person's initials). `available` is the space the stage has, used to fit
/// the speaker view and the strip; a call window's grid measures its own room.
pub fn video_stage(
    content: VideoStageContent,
    image: impl Fn(&SharedString) -> Option<VideoPicture>,
    available: Size<Pixels>,
    cx: &App,
) -> impl IntoElement {
    video_stage_with(content, image, available, None, cx)
}

/// [`video_stage`] with the [`ScreenViewer`] controls over a shared screen.
pub fn video_stage_with(
    content: VideoStageContent,
    image: impl Fn(&SharedString) -> Option<VideoPicture>,
    available: Size<Pixels>,
    viewer: Option<ScreenViewer>,
    cx: &App,
) -> impl IntoElement {
    video_stage_full(content, image, available, viewer, None, cx)
}

/// The name in a tile's bottom left corner.
fn name_tag(text: SharedString, speaking: bool, selector: Option<String>, cx: &App) -> gpui::Div {
    let tokens = parla_tokens(cx.theme());
    let colors = *cx.theme().colors();
    div()
        .absolute()
        .left(metrics::SPACE_3)
        .bottom(metrics::SPACE_3)
        .max_w_full()
        .px(metrics::SPACE_3)
        .py(metrics::SPACE_1)
        .rounded(metrics::radius_sm())
        .bg(colors.elevated_surface_background)
        .text_color(colors.text)
        .text_size(metrics::font_size_xs())
        .font_weight(metrics::font_weight_medium())
        .flex()
        .items_center()
        .gap(metrics::SPACE_1)
        // A speaking tile says it with the ring and this mark, never the
        // colour alone; the accessible label says it too.
        .when(speaking, |d| {
            let selector = selector.clone();
            d.child(
                div()
                    .debug_selector(move || selector.clone().unwrap_or_default())
                    .flex_none()
                    .child(
                        Icon::new(IconName::Volume)
                            .size(metrics::ICON_SIZE_SM)
                            .color(tokens.signal),
                    ),
            )
        })
        .child(div().min_w_0().truncate().child(text))
}

/// One camera tile of `width` by `height`, with its `frame` if it has one.
fn tile_element(
    i: usize,
    t: &VideoTileContent,
    frame: Option<VideoPicture>,
    width: Pixels,
    height: Pixels,
    selector: Option<String>,
    cx: &App,
) -> gpui::Stateful<gpui::Div> {
    let theme = cx.theme();
    let tokens = parla_tokens(theme);
    let colors = *theme.colors();
    let danger = theme.status().error;
    let warning = theme.status().warning;
    let face = match frame {
        Some(frame) => div()
            .debug_selector(move || format!("video-tile-{i}-image"))
            .size_full()
            .child(frame.element(ObjectFit::Cover))
            .into_any_element(),
        None => {
            // A strip tile is too short for the large avatar: a small one
            // sits above the name tag instead of under it.
            let small = height < metrics::LAYOUT_VIDEO_TILE;
            let avatar = div()
                .debug_selector(move || format!("video-tile-{i}-initials"))
                .flex_none()
                .child(avatar_sized_with(
                    t.name.clone(),
                    t.initials.clone(),
                    theme,
                    if small {
                        metrics::LAYOUT_AVATAR_SM
                    } else {
                        metrics::LAYOUT_AVATAR_LG
                    },
                    t.avatar.as_ref(),
                ));
            if small {
                div()
                    .size_full()
                    .flex()
                    .justify_center()
                    .items_start()
                    .pt(metrics::SPACE_1)
                    .child(avatar)
                    .into_any_element()
            } else {
                avatar.into_any_element()
            }
        }
    };
    let ring = t.speaking.then(|| {
        div()
            .debug_selector(move || format!("video-tile-{i}-speaking"))
            .absolute()
            .inset_0()
            .rounded(metrics::radius_lg())
            .border(metrics::border_width_strong())
            .border_color(tokens.signal)
    });
    // Muted (board LiveCall `.mute`): a mic-off badge in the top right
    // corner, on the danger colour; the tile's label says it in words.
    let muted = t.muted.then(|| {
        div()
            .debug_selector(move || format!("video-tile-{i}-muted"))
            .absolute()
            .top(metrics::SPACE_4)
            .right(metrics::SPACE_4)
            .size(metrics::SPACE_8)
            .rounded(metrics::radius_full())
            .flex()
            .items_center()
            .justify_center()
            .bg(danger)
            .child(
                Icon::new(IconName::MicOff)
                    .size(metrics::ICON_SIZE_SM)
                    .color(tokens.danger_text),
            )
    });
    // A raised hand (top left, opposite the mute badge): a hand icon in
    // the warning colour on the raised ground; the tile's label says it
    // in words.
    let hand = t.hand.then(|| {
        div()
            .debug_selector(move || format!("video-tile-{i}-hand"))
            .absolute()
            .top(metrics::SPACE_4)
            .left(metrics::SPACE_4)
            .size(metrics::SPACE_8)
            .rounded(metrics::radius_full())
            .flex()
            .items_center()
            .justify_center()
            .bg(colors.elevated_surface_background)
            .border(metrics::border_width_hairline())
            .border_color(tokens.border_subtle)
            .child(
                Icon::new(IconName::Hand)
                    .size(metrics::ICON_SIZE_SM)
                    .color(warning),
            )
    });
    // A reaction someone just sent: its emoji on a round raised ground at
    // the tile's bottom right, for a few seconds (the host removes it).
    let reaction = t.reaction.clone().map(|glyph| {
        div()
            .debug_selector(move || format!("video-tile-{i}-reaction"))
            .absolute()
            .right(metrics::SPACE_4)
            .bottom(metrics::SPACE_4)
            .px(metrics::SPACE_3)
            .py(metrics::SPACE_1)
            .rounded(metrics::radius_full())
            .bg(colors.elevated_surface_background)
            .border(metrics::border_width_hairline())
            .border_color(tokens.border_subtle)
            .text_size(metrics::font_size_3xl())
            .child(glyph)
    });
    div()
        .id(("video-tile", i))
        .debug_selector(move || format!("video-tile-{i}"))
        .role(gpui::Role::Image)
        .aria_label(t.label.clone())
        .relative()
        .flex_none()
        .w(width)
        .h(height)
        .rounded(metrics::radius_lg())
        .overflow_hidden()
        .border(metrics::border_width_hairline())
        .border_color(tokens.border_subtle)
        .bg(tokens.bg_sunken)
        .flex()
        .items_center()
        .justify_center()
        .child(face)
        .child(name_tag(t.name.clone(), t.speaking, selector, cx))
        .children(muted)
        .children(hand)
        .children(reaction)
        .children(ring)
}

/// Runs the [`LayoutToggle`].
pub type OnLayoutToggle = Rc<dyn Fn(&mut gpui::Window, &mut App)>;

/// The call window's Speaker / Grid switch, an icon button over the stage's
/// top left corner.
#[derive(Clone)]
pub struct LayoutToggle {
    /// The layout shown now; the button switches to the other one.
    pub mode: StageLayout,
    pub on: OnLayoutToggle,
}

/// [`video_stage_with`] with the [`LayoutToggle`] too.
pub fn video_stage_full(
    content: VideoStageContent,
    image: impl Fn(&SharedString) -> Option<VideoPicture>,
    available: Size<Pixels>,
    viewer: Option<ScreenViewer>,
    toggle: Option<LayoutToggle>,
    cx: &App,
) -> impl IntoElement {
    let theme = cx.theme();
    let tokens = parla_tokens(theme);
    let colors = *theme.colors();
    let tile = |i: usize,
                t: &VideoTileContent,
                width: Pixels,
                height: Pixels,
                selector: Option<String>| {
        let frame = if t.camera { image(&t.id) } else { None };
        tile_element(i, t, frame, width, height, selector, cx)
    };
    let mut stage = div()
        .debug_selector(|| "video-stage".to_string())
        .flex()
        .flex_col()
        .w_full()
        .gap(metrics::SPACE_4)
        .px(metrics::SPACE_5)
        .pb(metrics::SPACE_3);
    if content.fill {
        stage = stage.size_full().flex_1();
    } else {
        // Inline, the stage never takes more than this from the timeline; the
        // cameras scroll inside it.
        stage = stage.flex_none().max_h(metrics::LAYOUT_VIDEO_STAGE_MAX);
    }
    if let Some(s) = &content.screen {
        let mut view = div()
            .id("video-screen")
            .debug_selector(|| "video-screen".to_string())
            .role(gpui::Role::Image)
            .aria_label(s.label.clone())
            .relative()
            .w_full()
            .rounded(metrics::radius_lg())
            .overflow_hidden()
            .border(metrics::border_width_hairline())
            .border_color(tokens.border_subtle)
            .bg(tokens.bg_sunken)
            .flex()
            .items_center()
            .justify_center();
        view = if content.fill {
            // The screen keeps enough height to be readable; the strip takes
            // its fixed row below it.
            view.flex_1().min_h(metrics::LAYOUT_VIDEO_SCREEN_MIN)
        } else {
            view.h(metrics::LAYOUT_VIDEO_STAGE).flex_none()
        };
        let fit = match viewer.as_ref().map(|v| v.fit) {
            Some(ScreenFit::Actual) => ObjectFit::None,
            // A screen is shown whole by default: text must not be cut.
            _ => ObjectFit::Contain,
        };
        // Your own share has no viewer controls; its preview is off when it
        // would show the call window inside itself.
        let controls = viewer.filter(|_| !s.own).map(|v| screen_controls(v, cx));
        let paused = (s.own && !s.camera).then(|| {
            let l = i18n::Translate::localizer(cx);
            t!(l, "call-share-preview-paused").into_owned()
        });
        stage = stage.child(
            view.child(match image(&s.id) {
                // An image goes straight into the view: inside the wrapper of
                // `VideoPicture::element` it is laid out larger and cut.
                Some(VideoPicture::Image(i)) => img(i)
                    .debug_selector(|| "video-screen-image".to_string())
                    .size_full()
                    .object_fit(fit)
                    .into_any_element(),
                #[cfg(target_os = "macos")]
                Some(surface) => surface
                    .element(fit)
                    .debug_selector(|| "video-screen-image".to_string())
                    .into_any_element(),
                None => div()
                    .when(paused.is_some(), |d| {
                        d.debug_selector(|| "video-screen-paused".to_string())
                            .px(metrics::SPACE_8)
                            .text_center()
                    })
                    .text_size(metrics::font_size_sm())
                    .text_color(colors.text_muted)
                    .child(paused.map_or_else(|| s.name.clone(), SharedString::from))
                    .into_any_element(),
            })
            .child(name_tag(s.name.clone(), false, None, cx))
            .children(controls),
        );
    }
    // The cameras' strip: one row of small tiles that scrolls sideways
    // rather than wrapping. `first` is the index of its first tile.
    let make_strip = |first: usize| {
        let width = available.width - metrics::SPACE_5 - metrics::SPACE_5;
        let overflow =
            video_strip(content.tiles.len() + usize::from(content.more > 0), width).overflows;
        let mut strip = div()
            .id("video-strip")
            .debug_selector(|| "video-strip".to_string())
            .flex()
            .flex_none()
            .w_full()
            .gap(metrics::SPACE_3)
            .h(metrics::LAYOUT_VIDEO_STRIP_HEIGHT)
            .when(overflow, |d| d.overflow_x_scroll());
        for (i, t) in content.tiles.iter().enumerate() {
            let i = first + i;
            strip = strip.child(tile(
                i,
                t,
                metrics::LAYOUT_VIDEO_STRIP_WIDTH,
                metrics::LAYOUT_VIDEO_STRIP_HEIGHT,
                Some(format!("video-tile-{i}-speaking-icon")),
            ));
        }
        if content.more > 0 {
            strip = strip.child(
                div()
                    .debug_selector(|| "video-more".to_string())
                    .flex_none()
                    .flex()
                    .items_center()
                    .justify_center()
                    .w(metrics::LAYOUT_VIDEO_STRIP_WIDTH)
                    .h(metrics::LAYOUT_VIDEO_STRIP_HEIGHT)
                    .rounded(metrics::radius_lg())
                    .bg(tokens.bg_sunken)
                    .text_size(metrics::font_size_xs())
                    .text_color(colors.text_muted)
                    .child(content.more_label.clone()),
            );
        }
        strip
    };
    let layout_toggle = toggle.map(|t| layout_toggle_button(t, content.layout_label.clone(), cx));
    if content.screen.is_some() {
        stage = stage.child(make_strip(0));
        return stage;
    }
    if let Some(f) = &content.focus {
        // The speaker view: the focused person as large as the window allows
        // above the strip of the others.
        let has_strip = !content.tiles.is_empty() || content.more > 0;
        let strip_room = if has_strip {
            metrics::LAYOUT_VIDEO_STRIP_HEIGHT + metrics::SPACE_4
        } else {
            px(0.0)
        };
        let big = video_grid(
            1,
            available.width - metrics::SPACE_5 - metrics::SPACE_5,
            available.height - metrics::SPACE_5 - strip_room,
        );
        stage = stage.relative().child(
            div()
                .debug_selector(|| "video-speaker".to_string())
                .flex_1()
                .min_h_0()
                .flex()
                .items_center()
                .justify_center()
                .child(tile(
                    0,
                    f,
                    big.tile_width,
                    big.tile_height,
                    Some("video-tile-0-speaking-icon".to_string()),
                )),
        );
        if has_strip {
            stage = stage.child(make_strip(1));
        }
        return stage.children(layout_toggle);
    }
    stage = stage.when(layout_toggle.is_some(), |d| d.relative());
    // No screen: a grid. A call window fits every tile in the room the layout
    // gives it; inline, the tiles keep their token size and the grid scrolls
    // vertically.
    if content.fill {
        let frames: Vec<Option<VideoPicture>> = content
            .tiles
            .iter()
            .map(|t| if t.camera { image(&t.id) } else { None })
            .collect();
        stage = stage.min_h_0().child(fitted_grid(content, frames));
        return stage.children(layout_toggle);
    }
    let width = metrics::LAYOUT_VIDEO_TILE_WIDTH;
    let height = metrics::LAYOUT_VIDEO_TILE;
    // The rows that do not fit in the capped stage scroll.
    let mut grid = grid_base()
        .overflow_y_scroll()
        .max_h(metrics::LAYOUT_VIDEO_STAGE_MAX - metrics::SPACE_5);
    for (i, t) in content.tiles.iter().enumerate() {
        grid = grid.child(tile(
            i,
            t,
            width,
            height,
            Some(format!("video-tile-{i}-speaking-icon")),
        ));
    }
    if content.more > 0 {
        grid = grid.child(more_item(content.more_label.clone(), height, cx));
    }
    stage.child(grid).children(layout_toggle)
}

fn grid_base() -> gpui::Stateful<gpui::Div> {
    div()
        .id("video-grid")
        .debug_selector(|| "video-grid".to_string())
        .flex()
        .flex_wrap()
        .gap(metrics::SPACE_3)
        .max_w_full()
}

/// The grid's "+3 more".
fn more_item(label: SharedString, height: Pixels, cx: &App) -> gpui::Div {
    div()
        .debug_selector(|| "video-more".to_string())
        .flex()
        .items_center()
        .h(height)
        .px(metrics::SPACE_4)
        .text_size(metrics::font_size_sm())
        .text_color(cx.theme().colors().text_muted)
        .child(label)
}

/// The columns and tile size of a call window's grid: [`video_grid`], but never
/// under the strip's tile size. A grid at that size may be taller than the room.
fn call_grid(count: usize, width: Pixels, height: Pixels) -> VideoGrid {
    // A pixel spare and whole tiles: rounding never wraps a row early.
    let mut grid = video_grid(count, width - px(1.0), height);
    let min = metrics::LAYOUT_VIDEO_STRIP_WIDTH;
    grid.tile_width = grid.tile_width.floor();
    if grid.tile_width < min {
        let gap = f32::from(metrics::SPACE_3);
        let fit = (f32::from(width) + gap) / (f32::from(min) + gap);
        grid.columns = (fit.floor() as usize).clamp(1, count.max(1));
        grid.tile_width = min;
    }
    grid.tile_height = grid.tile_width / VIDEO_ASPECT;
    grid
}

/// The call window's grid, sized at layout time to the room it really has
/// (the chat panel and the window's chrome take some of the window). It is
/// centred when it fits; a taller one starts at the top and scrolls.
fn fitted_grid(content: VideoStageContent, frames: Vec<Option<VideoPicture>>) -> impl IntoElement {
    canvas(
        move |bounds, window, cx| {
            // "+3 more" takes a cell of its own.
            let more = content.more > 0;
            let count = content.tiles.len() + usize::from(more);
            let size = call_grid(count, bounds.size.width, bounds.size.height);
            // Auto margins centre a grid that fits and collapse for a taller
            // one.
            let mut grid = grid_base().justify_center().flex_none().my_auto();
            for (i, (t, frame)) in content.tiles.iter().zip(frames).enumerate() {
                grid = grid.child(tile_element(
                    i,
                    t,
                    frame,
                    size.tile_width,
                    size.tile_height,
                    Some(format!("video-tile-{i}-speaking-icon")),
                    cx,
                ));
            }
            if more {
                grid = grid.child(
                    more_item(content.more_label, size.tile_height, cx)
                        .w(size.tile_width)
                        .justify_center(),
                );
            }
            let mut area = div()
                .id("video-grid-scroll")
                .flex()
                .flex_col()
                .w(bounds.size.width)
                .h(bounds.size.height)
                .overflow_y_scroll()
                .child(grid)
                .into_any_element();
            area.prepaint_as_root(bounds.origin, bounds.size.into(), window, cx);
            area
        },
        |_, mut area, window, cx| area.paint(window, cx),
    )
    .flex_1()
    .min_h_0()
    .w_full()
}

/// The Speaker / Grid button: it names the layout it switches to (Grid view
/// while in the speaker view, Speaker view while in the grid).
fn layout_toggle_button(t: LayoutToggle, label: SharedString, cx: &App) -> impl IntoElement {
    let colors = *cx.theme().colors();
    let icon = match t.mode {
        StageLayout::Speaker => IconName::Grid,
        StageLayout::Grid => IconName::User,
    };
    let on = t.on;
    div()
        .debug_selector(|| "video-layout-toggle".to_string())
        .absolute()
        .top(metrics::SPACE_3)
        .left(metrics::SPACE_5)
        .p(metrics::SPACE_1)
        .rounded(metrics::radius_lg())
        .bg(colors.elevated_surface_background)
        .shadow(crate::controls::shadow(crate::controls::Shadow::Md))
        .child(crate::controls::icon_button(
            "video-layout-toggle",
            icon,
            label,
            &colors,
            move |window, cx| on(window, cx),
        ))
}

/// The viewer's controls, in the screen view's bottom right corner (the
/// name tag holds the left, the sharing pill the top): the Fit and
/// Actual size segments and Full screen.
fn screen_controls(v: ScreenViewer, cx: &App) -> impl IntoElement {
    let colors = *cx.theme().colors();
    let l = i18n::Translate::localizer(cx);
    let fit_label = t!(l, "call-screen-fit").into_owned();
    let segment = |id: &'static str, label: String, f: ScreenFit| {
        let on = v.on.clone();
        crate::controls::on_activate_app(
            crate::settings_controls::segment(id, label, v.fit == f, &colors)
                .role(gpui::Role::RadioButton)
                .aria_toggled(if v.fit == f {
                    gpui::Toggled::True
                } else {
                    gpui::Toggled::False
                }),
            move |window, cx| on(ScreenViewerEvent::Fit(f), window, cx),
        )
    };
    let full = v.full_screen.map(|on_now| {
        let on = v.on.clone();
        let label = if on_now {
            t!(l, "call-screen-exit-full-screen").into_owned()
        } else {
            t!(l, "call-screen-full-screen").into_owned()
        };
        crate::controls::icon_button(
            "video-screen-full-screen",
            IconName::Maximize,
            label.clone(),
            &colors,
            move |window, cx| on(ScreenViewerEvent::FullScreen, window, cx),
        )
        .debug_selector(|| "video-screen-full-screen".to_string())
    });
    div()
        .debug_selector(|| "video-screen-controls".to_string())
        .absolute()
        .bottom(metrics::SPACE_3)
        .right(metrics::SPACE_3)
        .flex()
        .items_center()
        .gap(metrics::SPACE_2)
        .p(metrics::SPACE_1)
        .rounded(metrics::radius_lg())
        .bg(colors.elevated_surface_background)
        .shadow(crate::controls::shadow(crate::controls::Shadow::Md))
        .child(crate::settings_controls::segmented_group(
            "video-screen-fit",
            fit_label.clone(),
            [
                segment("video-screen-fit", fit_label, ScreenFit::Fit),
                segment(
                    "video-screen-actual",
                    t!(l, "call-screen-actual").into_owned(),
                    ScreenFit::Actual,
                ),
            ],
            &colors,
        ))
        .children(full)
}

/// Packed BGRA as an image, taking the buffer as it is: no copy. `None` when
/// the size does not match it.
pub fn frame_image(width: u32, height: u32, bgra: Vec<u8>) -> Option<Arc<RenderImage>> {
    let buf = image::RgbaImage::from_raw(width, height, bgra)?;
    Some(Arc::new(RenderImage::new(vec![image::Frame::new(buf)])))
}

/// A video frame as an element paints it.
#[derive(Clone, Debug)]
pub enum VideoPicture {
    /// BGRA, uploaded to the sprite atlas. The host drops it from there
    /// ([`Self::into_image`]) once another frame replaced it.
    Image(Arc<RenderImage>),
    /// A YUV pixel buffer the GPU samples where it is and converts while it
    /// paints: no upload, nothing to drop.
    #[cfg(target_os = "macos")]
    Surface(objc2_core_foundation::CFRetained<objc2_core_video::CVPixelBuffer>),
}

impl VideoPicture {
    /// A BGRA frame, taking the buffer as it is: no copy. `None` when the
    /// size does not match it.
    pub fn bgra(width: u32, height: u32, bgra: Vec<u8>) -> Option<Self> {
        frame_image(width, height, bgra).map(Self::Image)
    }

    /// What the host has to drop from the atlas when this picture goes.
    pub fn into_image(self) -> Option<Arc<RenderImage>> {
        match self {
            Self::Image(image) => Some(image),
            #[cfg(target_os = "macos")]
            Self::Surface(_) => None,
        }
    }

    /// Fills its parent with the picture, cut at the parent's edges.
    pub fn element(self, fit: ObjectFit) -> gpui::Div {
        let picture = match self {
            Self::Image(image) => img(image).size_full().object_fit(fit).into_any_element(),
            #[cfg(target_os = "macos")]
            Self::Surface(buffer) => gpui::surface(buffer)
                .size_full()
                .object_fit(fit)
                .into_any_element(),
        };
        div().size_full().overflow_hidden().child(picture)
    }
}

/// The newest picture of a live video, with whether a paint has used it. Only
/// a painted image has an atlas texture to drop. A window that is covered or
/// minimised never paints while frames keep coming, so a view that kept every
/// replaced image for the next paint would grow without limit.
pub struct LivePicture {
    picture: VideoPicture,
    painted: Cell<bool>,
}

impl From<VideoPicture> for LivePicture {
    fn from(picture: VideoPicture) -> Self {
        Self {
            picture,
            painted: Cell::new(false),
        }
    }
}

impl LivePicture {
    pub fn picture(&self) -> &VideoPicture {
        &self.picture
    }

    /// Whether a paint has used it.
    pub fn painted(&self) -> bool {
        self.painted.get()
    }

    /// The picture for a paint: from now on it may have an atlas texture.
    pub fn paint(&self) -> VideoPicture {
        self.painted.set(true);
        self.picture.clone()
    }

    /// The image to drop from the atlas; `None`, freeing it here, when no
    /// paint has used it.
    pub fn retire(self) -> Option<Arc<RenderImage>> {
        self.painted
            .get()
            .then_some(self.picture)
            .and_then(VideoPicture::into_image)
    }
}
