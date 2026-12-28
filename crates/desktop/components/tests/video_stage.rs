//! The call's video stage: the grid of camera tiles (names, the speaking
//! ring, the self view), the large view of a shared screen, and which tiles
//! are shown (only those get frames).

use components::{
    MAX_VIDEO_TILES, StageLayout, VideoPicture, VideoStageModel, VideoTileModel, video_grid,
    video_stage, video_strip,
};
use gpui::px;
use gpui::{
    Context, IntoElement, ParentElement as _, Render, SharedString, Styled as _, TestAppContext,
    Window,
};
use themes::metrics;

fn tile(id: &str, speaking: bool) -> VideoTileModel {
    VideoTileModel {
        id: id.to_string().into(),
        name: format!("Person {id}").into(),
        speaking,
        own: false,
        muted: false,
        camera: true,
        avatar: None,
        face_name: None,
    }
}

fn own() -> VideoTileModel {
    VideoTileModel {
        id: "own".into(),
        name: "You".into(),
        speaking: false,
        own: true,
        muted: false,
        camera: true,
        avatar: None,
        face_name: None,
    }
}

#[test]
fn the_video_grid_caps_its_tiles_and_keeps_the_self_view() {
    let mut cameras: Vec<VideoTileModel> = (0..12).map(|i| tile(&i.to_string(), false)).collect();
    cameras.push(own());
    let m = VideoStageModel {
        cameras,
        screen: None,
        fill: false,
        focus: None,
        mode: StageLayout::Grid,
    };
    let l = m.layout();
    assert_eq!(l.tiles.len(), MAX_VIDEO_TILES);
    assert!(l.tiles.last().unwrap().own, "the self view always shows");
    assert_eq!(l.more, 13 - MAX_VIDEO_TILES);
    let shown = m.visible_ids();
    assert_eq!(shown.len(), MAX_VIDEO_TILES, "frames only for shown tiles");
    assert!(!shown.contains(&SharedString::from("11")));
}

#[test]
fn a_shared_screen_takes_the_large_video_view_and_cameras_a_strip() {
    let m = VideoStageModel {
        cameras: (0..6).map(|i| tile(&i.to_string(), i == 2)).collect(),
        screen: Some(tile("screen-a", false)),
        fill: false,
        focus: None,
        mode: StageLayout::Grid,
    };
    let l = m.layout();
    assert_eq!(l.screen.as_ref().map(|s| s.id.as_ref()), Some("screen-a"));
    assert!(l.tiles.len() < 6, "a strip under the screen");
    assert!(
        l.tiles.iter().any(|t| t.speaking),
        "the speaker stays in view"
    );
    assert!(m.visible_ids().contains(&SharedString::from("screen-a")));
    assert!(VideoStageModel::default().is_empty());
}

struct Host {
    model: VideoStageModel,
    image: VideoPicture,
}

impl Render for Host {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let image = self.image.clone();
        let content = self.model.content(cx);
        video_stage(
            content,
            move |id| (id.as_ref() == "a").then(|| image.clone()),
            gpui::size(gpui::px(600.0), gpui::px(400.0)),
            cx,
        )
    }
}

#[gpui::test]
fn the_video_stage_paints_tiles_with_and_without_a_frame(cx: &mut TestAppContext) {
    cx.update(|cx| {
        themes::init_default(cx);
        components::init(cx);
    });
    let image = VideoPicture::bgra(2, 2, vec![255; 16]).unwrap();
    let model = VideoStageModel {
        cameras: vec![tile("a", true), tile("b", false), own()],
        screen: Some(tile("s", false)),
        fill: false,
        focus: None,
        mode: StageLayout::Grid,
    };
    let (_v, vcx) = cx.add_window_view(move |_, _| Host { model, image });
    vcx.run_until_parked();
    assert!(vcx.debug_bounds("video-screen").is_some());
    assert!(vcx.debug_bounds("video-tile-0-image").is_some(), "a frame");
    assert!(
        vcx.debug_bounds("video-tile-1-initials").is_some(),
        "no frame yet: the initials"
    );
    assert!(vcx.debug_bounds("video-tile-0-speaking").is_some());
    assert!(vcx.debug_bounds("video-tile-1-speaking").is_none());
    assert!(
        vcx.debug_bounds("video-tile-0-speaking-icon").is_some(),
        "speaking is not shown by the ring's colour alone"
    );
    assert!(vcx.debug_bounds("video-tile-1-speaking-icon").is_none());
}

struct Filled {
    model: VideoStageModel,
}

impl Render for Filled {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let content = self.model.content(cx);
        video_stage(
            content,
            |_| None,
            gpui::size(gpui::px(600.0), gpui::px(500.0)),
            cx,
        )
    }
}

#[gpui::test]
fn a_stage_of_its_own_window_fills_it_and_centres_the_grid(cx: &mut TestAppContext) {
    cx.update(|cx| {
        themes::init_default(cx);
        components::init(cx);
    });
    let model = VideoStageModel {
        cameras: vec![tile("a", false), tile("b", false), own()],
        screen: None,
        fill: true,
        focus: None,
        mode: StageLayout::Grid,
    };
    let (_v, vcx) = cx.add_window_view(move |_, _| Filled { model });
    vcx.run_until_parked();
    let window = vcx.update(|w, _| w.bounds());
    let stage = vcx.debug_bounds("video-stage").expect("the stage");
    assert_eq!(
        stage.size.height, window.size.height,
        "the stage of a video window takes it all"
    );
    let first = vcx.debug_bounds("video-tile-0").expect("a tile");
    assert!(
        first.left() > stage.left() + metrics::SPACE_5,
        "the grid is centred, not flush left"
    );
}

#[gpui::test]
fn a_filled_stage_gives_the_shared_screen_the_height_left(cx: &mut TestAppContext) {
    cx.update(|cx| {
        themes::init_default(cx);
        components::init(cx);
    });
    let model = VideoStageModel {
        cameras: vec![tile("a", false), own()],
        screen: Some(tile("s", false)),
        fill: true,
        focus: None,
        mode: StageLayout::Grid,
    };
    let (_v, vcx) = cx.add_window_view(move |_, _| Filled { model });
    vcx.run_until_parked();
    let screen = vcx.debug_bounds("video-screen").expect("the screen");
    assert!(
        screen.size.height > metrics::LAYOUT_VIDEO_STAGE,
        "the screen grows past the fixed stage height"
    );
    let tile = vcx.debug_bounds("video-tile-0").expect("a tile");
    assert!(
        tile.top() > screen.bottom(),
        "the cameras sit in a strip under the screen"
    );
}

struct SharedScreen {
    model: VideoStageModel,
    image: VideoPicture,
}

impl Render for SharedScreen {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let image = self.image.clone();
        let content = self.model.content(cx);
        video_stage(
            content,
            move |id| (id.as_ref() == "s").then(|| image.clone()),
            gpui::size(gpui::px(600.0), gpui::px(500.0)),
            cx,
        )
    }
}

#[gpui::test]
fn a_shared_screen_picture_stays_inside_its_view(cx: &mut TestAppContext) {
    cx.update(|cx| {
        themes::init_default(cx);
        components::init(cx);
    });
    for fill in [true, false] {
        let image = VideoPicture::bgra(64, 36, vec![255; 64 * 36 * 4]).unwrap();
        let model = VideoStageModel {
            cameras: vec![tile("a", false), own()],
            screen: Some(tile("s", true)),
            fill,
            focus: None,
            mode: StageLayout::Grid,
        };
        let (_v, vcx) = cx.add_window_view(move |_, _| SharedScreen { model, image });
        // Wide and low, like a small call window: a picture as wide as the
        // view would be taller than it.
        vcx.simulate_resize(gpui::size(px(480.0), px(260.0)));
        vcx.run_until_parked();
        let screen = vcx.debug_bounds("video-screen").expect("the screen");
        let picture = vcx.debug_bounds("video-screen-image").expect("its picture");
        assert!(
            picture.top() >= screen.top() && picture.bottom() <= screen.bottom(),
            "fill {fill}: the picture {picture:?} is cut by its view {screen:?}"
        );
        assert!(
            picture.size.height > px(0.0),
            "fill {fill}: it has a height"
        );
    }
}

#[gpui::test]
fn an_inline_stage_keeps_the_fixed_screen_height_and_a_left_grid(cx: &mut TestAppContext) {
    cx.update(|cx| {
        themes::init_default(cx);
        components::init(cx);
    });
    let model = VideoStageModel {
        cameras: vec![tile("a", false), own()],
        screen: Some(tile("s", false)),
        fill: false,
        focus: None,
        mode: StageLayout::Grid,
    };
    let (_v, vcx) = cx.add_window_view(move |_, _| Filled { model });
    vcx.run_until_parked();
    let screen = vcx.debug_bounds("video-screen").expect("the screen");
    assert_eq!(screen.size.height, metrics::LAYOUT_VIDEO_STAGE);
    let stage = vcx.debug_bounds("video-stage").expect("the stage");
    let first = vcx.debug_bounds("video-tile-0").expect("a tile");
    assert_eq!(
        first.left(),
        stage.left() + metrics::SPACE_5,
        "an inline stage keeps its cameras at the start"
    );
}

#[test]
fn a_call_window_grid_fits_every_tile_at_every_count() {
    // The call window's minimum: 480x320 less the stage padding, the top
    // inset and the call bar.
    let (width, height) = (px(440.0), px(234.0));
    for count in 1..=MAX_VIDEO_TILES {
        let grid = video_grid(count, width, height);
        assert!(grid.columns > 0, "{count}: a column");
        assert!(grid.tile_width > px(0.0), "{count}: a tile");
        let rows = count.div_ceil(grid.columns);
        let used_width = grid.columns as f32 * f32::from(grid.tile_width)
            + f32::from(metrics::SPACE_3) * grid.columns.saturating_sub(1) as f32;
        let used_height = rows as f32 * f32::from(grid.tile_height)
            + f32::from(metrics::SPACE_3) * rows.saturating_sub(1) as f32;
        assert!(
            used_width <= f32::from(width) + 0.5,
            "{count}: {used_width} wide in {width:?}"
        );
        assert!(
            used_height <= f32::from(height) + 0.5,
            "{count}: {used_height} high in {height:?}"
        );
        let aspect = f32::from(grid.tile_width) / f32::from(grid.tile_height);
        assert!(
            (aspect - 16.0 / 9.0).abs() < 0.01,
            "{count}: a 16:9 tile, got {aspect}"
        );
    }
}

#[test]
fn a_strip_scrolls_only_when_its_tiles_do_not_fit() {
    assert!(
        video_strip(4, px(440.0)).overflows,
        "four strip tiles are wider than the call window's minimum"
    );
    assert!(!video_strip(2, px(440.0)).overflows, "two fit");
}

#[test]
fn the_mini_window_shows_the_speaker_alone() {
    let m = VideoStageModel {
        cameras: vec![own(), tile("a", false), tile("b", true)],
        screen: Some(tile("s", false)),
        fill: false,
        focus: None,
        mode: StageLayout::Grid,
    };
    let only = m.speaker_only();
    assert_eq!(only.cameras, vec![tile("b", true)], "the speaker");
    assert!(only.screen.is_none() && only.fill);

    let quiet = VideoStageModel {
        cameras: vec![own(), tile("a", false), tile("c", false)],
        ..Default::default()
    };
    assert_eq!(
        quiet.speaker_only().cameras,
        vec![tile("a", false)],
        "nobody speaks: the first other camera"
    );
    let alone = VideoStageModel {
        cameras: vec![own()],
        ..Default::default()
    };
    assert!(alone.speaker_only().is_empty(), "never the self view");
}

#[gpui::test]
fn a_muted_tile_shows_the_mute_badge_and_says_so(cx: &mut TestAppContext) {
    cx.update(|cx| {
        themes::init_default(cx);
        components::init(cx);
    });
    let muted = VideoTileModel {
        muted: true,
        ..tile("b", false)
    };
    let model = VideoStageModel {
        cameras: vec![tile("a", false), muted],
        screen: None,
        fill: true,
        focus: None,
        mode: StageLayout::Grid,
    };
    let content = cx.update(|cx| model.content(cx));
    assert_eq!(content.tiles[1].label.as_ref(), "Person b, muted");
    assert_eq!(content.tiles[0].label.as_ref(), "Person a");
    let (_v, vcx) = cx.add_window_view(move |_, _| Filled { model });
    vcx.run_until_parked();
    assert!(
        vcx.debug_bounds("video-tile-1-muted").is_some(),
        "the badge"
    );
    assert!(vcx.debug_bounds("video-tile-0-muted").is_none());
    let tile = vcx.debug_bounds("video-tile-1").expect("the tile");
    let badge = vcx.debug_bounds("video-tile-1-muted").expect("the badge");
    assert!(
        badge.top() < tile.top() + tile.size.height / 2.0
            && badge.left() > tile.left() + tile.size.width / 2.0,
        "the badge sits in the tile's top right corner: {tile:?} {badge:?}"
    );
}

fn avatar_tile(id: &str, speaking: bool) -> VideoTileModel {
    VideoTileModel {
        camera: false,
        ..tile(id, speaking)
    }
}

#[test]
fn an_avatar_tile_is_shown_but_asks_for_no_frames() {
    let m = VideoStageModel {
        cameras: vec![
            tile("camera:a", false),
            avatar_tile("camera:b", false),
            VideoTileModel {
                camera: false,
                ..own()
            },
        ],
        screen: None,
        fill: false,
        focus: None,
        mode: StageLayout::Grid,
    };
    assert_eq!(m.layout().tiles.len(), 3, "everyone has a tile");
    assert_eq!(
        m.visible_ids(),
        vec![SharedString::from("camera:a")],
        "only the camera asks for frames"
    );
}

#[gpui::test]
fn an_avatar_tile_paints_the_avatar_and_the_speaking_ring(cx: &mut TestAppContext) {
    cx.update(|cx| {
        themes::init_default(cx);
        components::init(cx);
    });
    let model = VideoStageModel {
        cameras: vec![avatar_tile("a", true), avatar_tile("b", false)],
        screen: None,
        fill: true,
        focus: None,
        mode: StageLayout::Grid,
    };
    let content = cx.update(|cx| model.content(cx));
    assert_eq!(content.tiles[0].label.as_ref(), "Person a, speaking");
    let (_v, vcx) = cx.add_window_view(move |_, _| Filled { model });
    vcx.run_until_parked();
    assert!(vcx.debug_bounds("video-tile-0-initials").is_some());
    assert!(vcx.debug_bounds("video-tile-0-speaking").is_some());
    assert!(vcx.debug_bounds("video-tile-0-speaking-icon").is_some());
    assert!(vcx.debug_bounds("video-tile-1-initials").is_some());
    assert!(vcx.debug_bounds("video-tile-1-speaking").is_none());
}

fn speaker(cameras: Vec<VideoTileModel>, focus: Option<&str>) -> VideoStageModel {
    VideoStageModel {
        cameras,
        screen: None,
        fill: true,
        focus: focus.map(|f| f.to_string().into()),
        mode: StageLayout::Speaker,
    }
}

#[test]
fn speaker_view_puts_the_focused_person_large_and_the_rest_in_a_strip() {
    let m = speaker(
        vec![tile("a", false), tile("b", true), tile("c", false), own()],
        Some("a"),
    );
    let l = m.layout();
    assert_eq!(l.focus.as_ref().map(|f| f.id.as_ref()), Some("a"));
    let ids: Vec<&str> = l.tiles.iter().map(|t| t.id.as_ref()).collect();
    assert_eq!(ids, vec!["b", "c", "own"], "the others, self view last");
    assert_eq!(l.more, 0);
    assert_eq!(
        m.visible_ids(),
        vec![
            SharedString::from("a"),
            "b".into(),
            "c".into(),
            "own".into()
        ]
    );
}

#[test]
fn speaker_view_without_a_focus_takes_a_speaker_else_the_first_other_never_self() {
    let m = speaker(vec![own(), tile("a", false), tile("b", true)], None);
    assert_eq!(m.layout().focus.unwrap().id.as_ref(), "b");
    let m = speaker(vec![own(), tile("a", false), tile("b", false)], None);
    assert_eq!(m.layout().focus.unwrap().id.as_ref(), "a");
    let m = speaker(vec![tile("a", false), own()], Some("gone"));
    assert_eq!(m.layout().focus.unwrap().id.as_ref(), "a", "stale focus");
    let m = speaker(vec![tile("a", false), own()], Some("own"));
    assert_eq!(
        m.layout().focus.unwrap().id.as_ref(),
        "a",
        "never the self view"
    );
    let alone = speaker(vec![own()], None);
    let l = alone.layout();
    assert_eq!(l.focus.unwrap().id.as_ref(), "own", "alone: the self view");
    assert!(l.tiles.is_empty());
}

#[test]
fn speaker_view_strip_is_capped_and_keeps_self_and_speakers() {
    let mut cameras: Vec<VideoTileModel> = (0..8).map(|i| tile(&i.to_string(), i == 6)).collect();
    cameras.push(own());
    let l = speaker(cameras, Some("0")).layout();
    assert_eq!(l.tiles.len(), components::MAX_STRIP_TILES);
    assert!(l.tiles.last().unwrap().own);
    assert!(l.tiles.iter().any(|t| t.id.as_ref() == "6"), "the speaker");
    assert_eq!(l.more, 9 - 1 - components::MAX_STRIP_TILES);
}

#[test]
fn grid_mode_a_screen_or_an_inline_stage_have_no_focus() {
    let cams = vec![tile("a", false), tile("b", false), own()];
    let mut m = speaker(cams.clone(), Some("a"));
    m.mode = StageLayout::Grid;
    assert!(m.layout().focus.is_none());
    let mut m = speaker(cams.clone(), Some("a"));
    m.fill = false;
    assert!(m.layout().focus.is_none(), "inline stays the grid");
    let mut m = speaker(cams, Some("a"));
    m.screen = Some(tile("s", false));
    let l = m.layout();
    assert!(
        l.focus.is_none() && l.screen.is_some(),
        "the screen is large"
    );
}

#[test]
fn the_mini_window_follows_the_focus() {
    let m = speaker(vec![own(), tile("a", false), tile("b", true)], Some("a"));
    assert_eq!(m.speaker_only().cameras, vec![tile("a", false)]);
}

#[gpui::test]
fn speaker_view_paints_a_large_tile_over_a_strip(cx: &mut TestAppContext) {
    cx.update(|cx| {
        themes::init_default(cx);
        components::init(cx);
    });
    let model = speaker(
        vec![avatar_tile("a", true), tile("b", false), own()],
        Some("a"),
    );
    let (_v, vcx) = cx.add_window_view(move |_, _| Filled { model });
    vcx.run_until_parked();
    let big = vcx.debug_bounds("video-tile-0").expect("the focused tile");
    let small = vcx.debug_bounds("video-tile-1").expect("a strip tile");
    assert!(big.size.width > small.size.width * 2.0, "{big:?} {small:?}");
    assert!(small.top() >= big.bottom(), "the strip is below");
    assert!(
        vcx.debug_bounds("video-tile-0-initials").is_some(),
        "avatar"
    );
    assert!(vcx.debug_bounds("video-tile-0-speaking").is_some());
    assert!(vcx.debug_bounds("video-tile-0-speaking-icon").is_some());
    assert!(vcx.debug_bounds("video-strip").is_some());
}

#[gpui::test]
fn the_own_tiles_initials_come_from_the_real_name_not_you(cx: &mut TestAppContext) {
    cx.update(|cx| {
        themes::init_default(cx);
        components::init(cx);
    });
    let named = VideoTileModel {
        face_name: Some("Ada Lovelace".into()),
        camera: false,
        ..own()
    };
    let plain = VideoTileModel {
        camera: false,
        ..own()
    };
    let content = |own: VideoTileModel, cx: &mut TestAppContext| {
        let model = VideoStageModel {
            cameras: vec![tile("a", false), own],
            ..Default::default()
        };
        cx.update(|cx| model.content(cx))
    };
    let c = content(named, cx);
    assert_eq!(c.tiles[1].initials.as_ref(), "AL");
    assert_eq!(c.tiles[1].name.as_ref(), "You", "the name tag stays");
    let c = content(plain, cx);
    assert_eq!(c.tiles[1].initials.as_ref(), "YO", "none: the name");
}

#[gpui::test]
fn a_raised_hand_and_a_reaction_show_on_their_tile_and_in_its_label(cx: &mut TestAppContext) {
    cx.update(|cx| {
        themes::init_default(cx);
        components::init(cx);
    });
    let model = VideoStageModel {
        cameras: vec![tile("a", false), tile("b", false)],
        screen: None,
        fill: true,
        focus: None,
        mode: StageLayout::Grid,
    };
    let mut content = cx.update(|cx| model.content(cx));
    cx.update(|cx| {
        content.set_gestures(
            |id| id == "b",
            |id| (id == "b").then(|| SharedString::from("clap")),
            cx,
        )
    });
    assert!(!content.tiles[0].hand && content.tiles[0].reaction.is_none());
    assert!(content.tiles[1].hand);
    assert_eq!(content.tiles[1].reaction.as_deref(), Some("\u{1f44f}"));
    assert_eq!(
        content.tiles[1].label.as_ref(),
        "Person b, hand raised, reacted \u{1f44f}"
    );
    assert_eq!(content.tiles[0].label.as_ref(), "Person a", "no change");

    struct Painted(components::VideoStageContent);
    impl Render for Painted {
        fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            video_stage(
                self.0.clone(),
                |_| None,
                gpui::size(gpui::px(600.0), gpui::px(500.0)),
                cx,
            )
        }
    }
    let (_v, vcx) = cx.add_window_view(move |_, _| Painted(content));
    vcx.run_until_parked();
    assert!(vcx.debug_bounds("video-tile-1-hand").is_some());
    assert!(vcx.debug_bounds("video-tile-1-reaction").is_some());
    assert!(vcx.debug_bounds("video-tile-0-hand").is_none());
    assert!(vcx.debug_bounds("video-tile-0-reaction").is_none());
    let tile = vcx.debug_bounds("video-tile-1").unwrap();
    let hand = vcx.debug_bounds("video-tile-1-hand").unwrap();
    let reaction = vcx.debug_bounds("video-tile-1-reaction").unwrap();
    assert!(hand.left() < tile.left() + tile.size.width / 2.0, "left");
    assert!(
        reaction.left() > tile.left() + tile.size.width / 2.0,
        "right"
    );
}

#[gpui::test]
fn a_filled_stage_centres_the_grid_vertically_for_any_count(cx: &mut TestAppContext) {
    cx.update(|cx| {
        themes::init_default(cx);
        components::init(cx);
    });
    for count in [1usize, 2, 5] {
        let mut cameras: Vec<VideoTileModel> =
            (1..count).map(|i| tile(&i.to_string(), false)).collect();
        cameras.push(own());
        let model = VideoStageModel {
            cameras,
            screen: None,
            fill: true,
            focus: None,
            mode: StageLayout::Grid,
        };
        let (_v, vcx) = cx.add_window_view(move |_, _| Filled { model });
        vcx.run_until_parked();
        let stage = vcx.debug_bounds("video-stage").expect("the stage");
        let grid = vcx.debug_bounds("video-grid").expect("the grid");
        let above = grid.top() - stage.top();
        // The stage's bottom padding is not free space.
        let below = stage.bottom() - grid.bottom() - metrics::SPACE_3;
        assert!(
            (above - below).abs() <= gpui::px(1.0),
            "{count} tiles: {above:?} above, {below:?} below"
        );
    }
}

/// A filled stage told it has more room than it gets, as when the chat panel
/// takes part of the call window.
struct Narrowed {
    model: VideoStageModel,
    told: gpui::Size<gpui::Pixels>,
    real_width: gpui::Pixels,
}

impl Render for Narrowed {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let content = self.model.content(cx);
        gpui::div()
            .h_full()
            .w(self.real_width)
            .flex()
            .flex_col()
            .child(video_stage(content, |_| None, self.told, cx))
    }
}

/// A grid taller than its stage starts at the top (no tile above the stage)
/// and scrolls to its last item.
fn assert_top_aligned_and_scrolls(
    cx: &mut TestAppContext,
    count: usize,
    window: gpui::Size<gpui::Pixels>,
    real_width: gpui::Pixels,
) {
    cx.update(|cx| {
        themes::init_default(cx);
        components::init(cx);
    });
    let mut cameras: Vec<VideoTileModel> =
        (1..count).map(|i| tile(&i.to_string(), false)).collect();
    cameras.push(own());
    let model = VideoStageModel {
        cameras,
        screen: None,
        fill: true,
        focus: None,
        mode: StageLayout::Grid,
    };
    let (_v, vcx) = cx.add_window_view(move |_, _| Narrowed {
        model,
        told: gpui::size(window.width, window.height),
        real_width,
    });
    vcx.simulate_resize(window);
    vcx.run_until_parked();
    let stage = vcx.debug_bounds("video-stage").expect("the stage");
    let grid = vcx.debug_bounds("video-grid").expect("the grid");
    assert!(
        grid.size.height > stage.size.height,
        "the case overflows: grid {grid:?}, stage {stage:?}"
    );
    let first = vcx.debug_bounds("video-tile-0").expect("a tile");
    assert!(
        first.top() >= stage.top(),
        "the first tile is cut: {first:?}"
    );
    assert_eq!(first.size.width, metrics::LAYOUT_VIDEO_STRIP_WIDTH);

    vcx.simulate_event(gpui::ScrollEvent {
        position: stage.center(),
        delta: gpui::ScrollDelta::Pixels(gpui::point(px(0.0), px(-5000.0))),
        source: gpui::ScrollSource::Pointer,
        ..Default::default()
    });
    vcx.run_until_parked();
    let grid = vcx.debug_bounds("video-grid").expect("the grid");
    assert!(
        grid.bottom() <= stage.bottom(),
        "the end is out of reach: grid {grid:?}, stage {stage:?}"
    );
}

/// Every tile and the "+N more" item sit whole inside the stage, which is
/// narrower than the host said (the chat panel), and the grid is centred.
fn assert_fits_and_centres(cx: &mut TestAppContext, count: usize, chat: gpui::Pixels) {
    cx.update(|cx| {
        themes::init_default(cx);
        components::init(cx);
    });
    let mut cameras: Vec<VideoTileModel> =
        (1..count).map(|i| tile(&i.to_string(), false)).collect();
    cameras.push(own());
    let model = VideoStageModel {
        cameras,
        screen: None,
        fill: true,
        focus: None,
        mode: StageLayout::Grid,
    };
    let window = gpui::size(px(1280.0), px(700.0));
    let (_v, vcx) = cx.add_window_view(move |_, _| Narrowed {
        model,
        told: window,
        real_width: window.width - chat,
    });
    vcx.simulate_resize(window);
    vcx.run_until_parked();
    let stage = vcx.debug_bounds("video-stage").expect("the stage");
    let grid = vcx.debug_bounds("video-grid").expect("the grid");
    let shown = count.min(MAX_VIDEO_TILES);
    let mut items: Vec<String> = (0..shown).map(|i| format!("video-tile-{i}")).collect();
    if count > shown {
        items.push("video-more".to_string());
    }
    for name in items {
        let b = vcx
            .debug_bounds(Box::leak(name.clone().into_boxed_str()))
            .expect("an item");
        assert!(
            b.left() >= stage.left()
                && b.right() <= stage.right()
                && b.top() >= stage.top()
                && b.bottom() <= stage.bottom(),
            "{count} people: {name} is cut: {b:?} in {stage:?}"
        );
    }
    let above = grid.top() - stage.top();
    let below = stage.bottom() - grid.bottom() - metrics::SPACE_3;
    assert!(
        (above - below).abs() <= px(1.0),
        "{count} people: {above:?} above, {below:?} below"
    );
}

#[gpui::test]
fn a_grid_beside_the_chat_fits_and_centres(cx: &mut TestAppContext) {
    assert_fits_and_centres(cx, 4, metrics::layout_detail_panel());
}

#[gpui::test]
fn a_grid_with_ten_or_more_people_fits_and_centres(cx: &mut TestAppContext) {
    assert_fits_and_centres(cx, MAX_VIDEO_TILES + 3, px(0.0));
}

#[gpui::test]
fn a_grid_with_ten_or_more_people_beside_the_chat_fits_and_centres(cx: &mut TestAppContext) {
    assert_fits_and_centres(cx, MAX_VIDEO_TILES + 3, metrics::layout_detail_panel());
}

#[gpui::test]
fn a_grid_of_minimum_tiles_that_overflows_starts_at_the_top_and_scrolls(cx: &mut TestAppContext) {
    let window = gpui::size(px(480.0), px(200.0));
    assert_top_aligned_and_scrolls(cx, MAX_VIDEO_TILES + 3, window, window.width);
}

#[gpui::test]
fn my_own_shared_screen_has_no_viewer_controls_and_says_when_paused(cx: &mut TestAppContext) {
    cx.update(|cx| {
        themes::init_default(cx);
        components::init(cx);
    });
    let share = |camera: bool| VideoTileModel {
        own: true,
        camera,
        name: "Display 1".into(),
        ..tile("own-screen", false)
    };
    for camera in [true, false] {
        let model = VideoStageModel {
            cameras: vec![own()],
            screen: Some(share(camera)),
            fill: true,
            focus: None,
            mode: StageLayout::Grid,
        };
        assert_eq!(
            model
                .visible_ids()
                .contains(&SharedString::from("own-screen")),
            camera
        );
        let content = cx.update(|cx| model.content(cx));
        assert_eq!(
            content.screen.as_ref().unwrap().label.as_ref(),
            "You are sharing Display 1"
        );
        let (_v, vcx) = cx.add_window_view(move |_, _| Filled { model });
        vcx.run_until_parked();
        assert!(vcx.debug_bounds("video-screen").is_some());
        assert!(vcx.debug_bounds("video-screen-controls").is_none());
        assert_eq!(vcx.debug_bounds("video-screen-paused").is_some(), !camera);
    }
}
