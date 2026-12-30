//! The clip card's playback controls in a timeline: buttons, the seek bar,
//! keys on the focused card, focus kept by the composer, and captions fetched
//! on demand with a size cap.

use crate::common;

use std::cell::RefCell;
use std::path::Path;
use std::rc::Rc;
use std::sync::Arc;

use components::clip::{ClipAction, ClipController};
use components::platform::{ClipError, Frame, VideoPlayer};
use components::timeline::CaptionsDone;
use components::{Timeline, TimelineSource};
use domain::test_support::{cid, member, msg, uid};
use domain::{
    Capabilities, ConversationId, FileId, FileKind, FileRef, HistoryPage, Input, Member, MessageId,
    MessageWindow, ProviderExt, RemoteUrl, UserId, VideoInfo, WorkspaceState, reduce,
};
use gpui::{
    App, AppContext as _, Context, Entity, FocusHandle, IntoElement, KeyDownEvent, Modifiers,
    ParentElement as _, Render, Styled as _, TestAppContext, VisualTestContext, Window, div,
    prelude::*,
};
use settings::{Clock, WorkspaceKey};

const VTT: &str =
    "WEBVTT\n\n00:00.000 --> 00:10.000\nHello there\n\n00:10.000 --> 00:20.000\nLater\n";

fn url(s: &str) -> RemoteUrl {
    RemoteUrl(Arc::from(s))
}

fn clip_file() -> FileRef {
    FileRef {
        id: FileId(Arc::from("V1")),
        name: Arc::from("walkthrough.mp4"),
        title: None,
        mime: Arc::from("video/mp4"),
        size: 4096,
        kind: FileKind::Video,
        thumbs: Arc::from([]),
        animated: [].into(),
        download: None,
        preview: None,
        video: Some(VideoInfo {
            mp4_low: Some(url("https://files.example/low.mp4")),
            mp4: None,
            poster: None,
            duration_ms: Some(60_000),
            vtt: Some(url("https://files.example/clip.vtt")),
            ..Default::default()
        }),
        tombstone: false,
        lines: None,
        ext: ProviderExt::none(),
    }
}

fn clip_msg() -> MessageId {
    msg("C1", "1000.000001", "").id
}

type Log = Rc<RefCell<(Vec<String>, u64)>>;

struct Fake(Log);

impl VideoPlayer for Fake {
    fn open(&mut self, _: &Path) -> Result<(), ClipError> {
        Ok(())
    }
    fn play(&mut self) {
        self.0.borrow_mut().0.push("play".into());
    }
    fn pause(&mut self) {
        self.0.borrow_mut().0.push("pause".into());
    }
    fn seek(&mut self, ms: u64) {
        let mut l = self.0.borrow_mut();
        l.0.push(format!("seek {ms}"));
        l.1 = ms;
    }
    fn frame(&mut self) -> Option<Frame> {
        None
    }
    fn position_ms(&self) -> u64 {
        self.0.borrow().1
    }
    /// What a decoder reports for a file the provider gave no length for.
    fn duration_ms(&self) -> Option<u64> {
        Some(42_000)
    }
    fn set_rate(&mut self, rate: f32) {
        self.0.borrow_mut().0.push(format!("rate {rate}"));
    }
    fn set_muted(&mut self, muted: bool) {
        self.0.borrow_mut().0.push(format!("muted {muted}"));
    }
    fn set_volume(&mut self, v: f32) {
        self.0.borrow_mut().0.push(format!("volume {v}"));
    }
}

/// What the source's caption fetch answers.
#[derive(Clone)]
enum Answer {
    Captions,
    TooLarge,
}

/// A clip handed to the viewer: file, position, playing, full screen.
type Opened = Rc<RefCell<Vec<(String, u64, bool, bool)>>>;

struct Src {
    state: WorkspaceState,
    fetched: Rc<RefCell<Vec<(String, u64)>>>,
    answer: Answer,
    opened: Opened,
    /// Whether the viewer window opens for a clip handed to it.
    viewer_opens: Rc<std::cell::Cell<bool>>,
}

impl TimelineSource for Src {
    fn window(&self, c: &ConversationId) -> Option<&MessageWindow> {
        self.state.windows.get(c)
    }
    fn member(&self, u: &UserId) -> Option<&Member> {
        self.state.members.get(u)
    }
    fn self_user(&self) -> Option<&UserId> {
        self.state.self_user.as_ref()
    }
    fn capabilities(&self) -> &Capabilities {
        static CAPS: std::sync::OnceLock<Capabilities> = std::sync::OnceLock::new();
        CAPS.get_or_init(Capabilities::default)
    }
    fn load_older(&mut self, _: ConversationId, _: &mut App) {}
    fn edit(&mut self, _: MessageId, _: String, _: &mut App) {}
    fn delete(&mut self, _: MessageId, _: &mut App) {}
    fn react(&mut self, _: MessageId, _: domain::EmojiRef, _: bool, _: &mut App) {}
    fn custom_emoji(&self) -> Vec<domain::CustomEmoji> {
        Vec::new()
    }
    fn fetch_captions(&mut self, url: RemoteUrl, max: u64, done: CaptionsDone, cx: &mut App) {
        self.fetched.borrow_mut().push((url.0.to_string(), max));
        match self.answer {
            Answer::Captions => done(Ok(VTT.as_bytes().to_vec()), cx),
            Answer::TooLarge => done(Err("too large".into()), cx),
        }
    }
    fn open_clip(
        &mut self,
        gallery: components::media_viewer::Gallery,
        clip: components::clip::ClipHandoff,
        full_screen: bool,
        done: components::timeline::ClipOpened,
        cx: &mut App,
    ) {
        let file = gallery.current().expect("the clip").file.id.0.to_string();
        self.opened
            .borrow_mut()
            .push((file, clip.position_ms, clip.playing, full_screen));
        // Answered at once, inside the timeline's own update, as a source may.
        if self.viewer_opens.get() {
            done(Ok(()), cx)
        } else {
            done(Err(clip), cx)
        }
    }
}

/// The timeline under a stand-in composer that holds keyboard focus and
/// records the keys it gets; the root records every key that bubbles up.
struct Root {
    composer: FocusHandle,
    timeline: Entity<Timeline<Src>>,
    typed: Rc<RefCell<Vec<String>>>,
    bubbled: Rc<RefCell<Vec<String>>>,
}

impl Render for Root {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let (typed, bubbled) = (self.typed.clone(), self.bubbled.clone());
        div()
            .size_full()
            .flex()
            .flex_col()
            .on_key_down(move |ev: &KeyDownEvent, _, _| {
                bubbled.borrow_mut().push(ev.keystroke.key.clone())
            })
            .child(div().flex_1().child(self.timeline.clone()))
            .child(
                div()
                    .id("composer")
                    .track_focus(&self.composer)
                    .on_key_down(move |ev: &KeyDownEvent, _, _| {
                        typed.borrow_mut().push(ev.keystroke.key.clone())
                    })
                    .child("composer"),
            )
    }
}

struct Setup<'a> {
    root: gpui::Entity<Root>,
    vcx: &'a mut VisualTestContext,
    log: Log,
    fetched: Rc<RefCell<Vec<(String, u64)>>>,
    typed: Rc<RefCell<Vec<String>>>,
    bubbled: Rc<RefCell<Vec<String>>>,
    opened: Opened,
    viewer_opens: Rc<std::cell::Cell<bool>>,
    _dir: tempfile::TempDir,
}

/// A timeline with one clip; `open` puts a playing controller on it.
fn setup(cx: &mut TestAppContext, answer: Answer, open: bool) -> Setup<'_> {
    setup_with(cx, answer, open, clip_file())
}

/// [`setup`] with `file` as the clip.
fn setup_with(cx: &mut TestAppContext, answer: Answer, open: bool, file: FileRef) -> Setup<'_> {
    setup_row(cx, answer, open, file, "clip", false)
}

/// [`setup_with`] with the clip's message saying `text`; `grouped` puts an
/// earlier message of the same author above it, so it has no header.
fn setup_row<'a>(
    cx: &'a mut TestAppContext,
    answer: Answer,
    open: bool,
    file: FileRef,
    text: &str,
    grouped: bool,
) -> Setup<'a> {
    cx.update(|cx| {
        themes::init_default(cx);
        components::init(cx);
    });
    let mut state = WorkspaceState::new(WorkspaceKey::new("fake", "w1"), 1000);
    state.self_user = Some(uid("u1"));
    state.members.insert(uid("u2"), member("u2", "Bob"));
    let mut m = msg("C1", "1000.000001", text);
    m.author = Some(uid("u2"));
    m.files = Arc::from([file.clone()]);
    let mut messages = vec![m];
    if grouped {
        let mut earlier = msg("C1", "999.000001", "werwer");
        earlier.author = Some(uid("u2"));
        messages.insert(0, earlier);
    }
    reduce(
        &mut state,
        Input::HistoryLoaded {
            conversation: cid("C1"),
            page: HistoryPage {
                messages,
                has_more: false,
                thread_read: None,
            },
        },
    );
    let fetched = Rc::new(RefCell::new(Vec::new()));
    let opened: Opened = Rc::default();
    let (typed, bubbled) = (Rc::default(), Rc::default());
    let (f, t, b) = (fetched.clone(), Rc::clone(&typed), Rc::clone(&bubbled));
    let o = opened.clone();
    let viewer_opens = Rc::new(std::cell::Cell::new(true));
    let vo = viewer_opens.clone();
    let (root, vcx) = cx.add_window_view(move |window, cx| {
        let src = cx.new(move |_| Src {
            state,
            fetched: f,
            answer,
            opened: o,
            viewer_opens: vo,
        });
        let timeline = cx.new(|cx| Timeline::new(src, cid("C1"), Clock::H24, cx));
        let composer = cx.focus_handle();
        window.focus(&composer, cx);
        Root {
            composer,
            timeline,
            typed: t,
            bubbled: b,
        }
    });
    let dir = tempfile::tempdir().unwrap();
    let log: Log = Rc::default();
    if open {
        let l = log.clone();
        let mut ctl = ClipController::new(
            &file,
            dir.path(),
            Box::new(move || Box::new(Fake(l.clone()))),
        );
        assert!(matches!(ctl.click(), ClipAction::Download { .. }));
        ctl.downloaded();
        let timeline = root.read_with(vcx, |r, _| r.timeline.clone());
        timeline.update(vcx, |t, cx| t.insert_clip(file, clip_msg(), ctl, cx));
    }
    vcx.run_until_parked();
    vcx.update(|w, cx| w.draw(cx).clear(cx));
    log.borrow_mut().0.clear();
    Setup {
        root,
        vcx,
        log,
        fetched,
        typed,
        bubbled,
        opened,
        viewer_opens,
        _dir: dir,
    }
}

fn redraw(vcx: &mut VisualTestContext) {
    vcx.run_until_parked();
    vcx.update(|w, cx| w.draw(cx).clear(cx));
}

fn click(vcx: &mut VisualTestContext, sel: &'static str) {
    let at = vcx
        .debug_bounds(sel)
        .unwrap_or_else(|| panic!("{sel}"))
        .center();
    vcx.simulate_click(at, Modifiers::none());
    redraw(vcx);
}

fn calls(log: &Log) -> Vec<String> {
    log.borrow().0.clone()
}

#[gpui::test]
fn buttons_work_without_toggling_the_card(cx: &mut TestAppContext) {
    let s = setup(cx, Answer::Captions, true);
    for sel in [
        "clip-play-pause",
        "clip-seek",
        "clip-speed",
        "clip-mute",
        "clip-volume",
        "clip-captions",
    ] {
        assert!(s.vcx.debug_bounds(sel).is_some(), "{sel} is drawn");
    }
    // Speed opens the menu; a row plays at that speed and closes it.
    click(s.vcx, "clip-speed");
    assert!(
        s.vcx.debug_bounds("clip-speed-menu").is_some(),
        "the menu opens"
    );
    assert!(calls(&s.log).is_empty(), "opening the menu changes nothing");
    click(s.vcx, "clip-speed-option-3");
    assert_eq!(calls(&s.log), vec!["rate 1.5".to_string()]);
    assert!(
        s.vcx.debug_bounds("clip-speed-menu").is_none(),
        "and closes"
    );
    click(s.vcx, "clip-mute");
    assert_eq!(calls(&s.log).last().unwrap(), "muted true");
    click(s.vcx, "clip-play-pause");
    assert_eq!(calls(&s.log).last().unwrap(), "pause");
    assert!(
        !calls(&s.log).contains(&"play".to_string()),
        "a control press does not also toggle the card"
    );
}

#[gpui::test]
fn the_seek_bar_seeks_where_pressed_and_follows_a_drag(cx: &mut TestAppContext) {
    let s = setup(cx, Answer::Captions, true);
    let b = s.vcx.debug_bounds("clip-seek").unwrap();
    s.vcx.simulate_click(b.center(), Modifiers::none());
    redraw(s.vcx);
    let pos = s.log.borrow().1;
    assert!(
        (28_000..=32_000).contains(&pos),
        "the middle of a minute: {pos}"
    );
    assert!(!calls(&s.log).contains(&"pause".to_string()));
    // Press near the start, drag to three quarters.
    let y = b.center().y;
    let x = |f: f32| b.origin.x + b.size.width * f;
    s.vcx.simulate_mouse_down(
        gpui::point(x(0.1), y),
        gpui::MouseButton::Left,
        Modifiers::none(),
    );
    s.vcx.simulate_mouse_move(
        gpui::point(x(0.75), y),
        Some(gpui::MouseButton::Left),
        Modifiers::none(),
    );
    s.vcx.simulate_mouse_up(
        gpui::point(x(0.75), y),
        gpui::MouseButton::Left,
        Modifiers::none(),
    );
    redraw(s.vcx);
    let pos = s.log.borrow().1;
    assert!((40_000..=50_000).contains(&pos), "dragged to {pos}");
}

#[gpui::test]
fn bars_take_arrow_keys(cx: &mut TestAppContext) {
    let s = setup(cx, Answer::Captions, true);
    // The day pill, the card, then the seek bar (drawn above the button row).
    for _ in 0..3 {
        s.vcx.update(|w, cx| w.focus_next(cx));
    }
    s.vcx.simulate_keystrokes("right right");
    redraw(s.vcx);
    assert_eq!(s.log.borrow().1, 10_000);
    s.vcx.simulate_keystrokes("end");
    redraw(s.vcx);
    // The end (a playing clip then rewinds, as at its natural end).
    assert!(calls(&s.log).contains(&"seek 60000".to_string()));
    s.vcx.simulate_keystrokes("home");
    redraw(s.vcx);
    assert_eq!(s.log.borrow().1, 0);
    // Play and pause, mute, then the volume bar (the board's order).
    for _ in 0..3 {
        s.vcx.update(|w, cx| w.focus_next(cx));
    }
    s.vcx.simulate_keystrokes("down down");
    redraw(s.vcx);
    assert!(
        calls(&s.log).iter().any(|c| c.starts_with("volume 0.8")),
        "{:?}",
        calls(&s.log)
    );
    s.vcx.simulate_keystrokes("end");
    redraw(s.vcx);
    assert_eq!(calls(&s.log).last().unwrap(), "volume 1");
}

#[gpui::test]
fn a_click_on_the_card_keeps_typing_in_the_composer(cx: &mut TestAppContext) {
    let s = setup(cx, Answer::Captions, true);
    click(s.vcx, "file-card-V1");
    assert_eq!(calls(&s.log), vec!["pause".to_string()]);
    click(s.vcx, "clip-speed");
    s.vcx.simulate_keystrokes("a");
    assert_eq!(*s.typed.borrow(), ["a"], "the composer keeps focus");
}

#[gpui::test]
fn keys_on_the_card_reached_with_tab(cx: &mut TestAppContext) {
    let s = setup(cx, Answer::Captions, true);
    // The day pill first, then the card.
    s.vcx.update(|w, cx| w.focus_next(cx));
    s.vcx.update(|w, cx| w.focus_next(cx));
    s.vcx.simulate_keystrokes("right");
    redraw(s.vcx);
    assert_eq!(s.log.borrow().1, 5_000);
    s.vcx.simulate_keystrokes("left left");
    redraw(s.vcx);
    assert_eq!(s.log.borrow().1, 0, "clamped at the start");
    s.vcx.simulate_keystrokes("m");
    redraw(s.vcx);
    assert_eq!(calls(&s.log).last().unwrap(), "muted true");
    s.vcx.simulate_keystrokes("space");
    redraw(s.vcx);
    assert_eq!(calls(&s.log).last().unwrap(), "pause");
    assert!(
        s.bubbled.borrow().is_empty(),
        "handled keys stop at the card"
    );
}

#[gpui::test]
fn arrows_on_a_closed_clip_are_not_swallowed(cx: &mut TestAppContext) {
    let s = setup(cx, Answer::Captions, false);
    s.vcx.update(|w, cx| w.focus_next(cx));
    s.vcx.simulate_keystrokes("left right");
    assert_eq!(*s.bubbled.borrow(), ["left", "right"]);
}

#[gpui::test]
fn captions_are_fetched_on_demand_with_a_cap_and_shown(cx: &mut TestAppContext) {
    let s = setup(cx, Answer::Captions, true);
    assert!(
        s.vcx.debug_bounds("clip-caption").is_none(),
        "off by default"
    );
    assert!(
        s.fetched.borrow().is_empty(),
        "nothing fetched before asked"
    );
    click(s.vcx, "clip-captions");
    redraw(s.vcx);
    assert_eq!(
        *s.fetched.borrow(),
        [(
            "https://files.example/clip.vtt".to_string(),
            components::vtt::MAX_BYTES as u64
        )]
    );
    assert!(s.vcx.debug_bounds("clip-caption").is_some());
    click(s.vcx, "clip-captions");
    assert!(s.vcx.debug_bounds("clip-caption").is_none());
    click(s.vcx, "clip-captions");
    assert_eq!(s.fetched.borrow().len(), 1, "fetched once");
}

#[gpui::test]
fn captions_too_large_show_a_short_error(cx: &mut TestAppContext) {
    let s = setup(cx, Answer::TooLarge, true);
    click(s.vcx, "clip-captions");
    redraw(s.vcx);
    assert!(s.vcx.debug_bounds("clip-caption").is_none());
    assert!(s.vcx.debug_bounds("clip-captions-error").is_some());
}

#[gpui::test]
fn open_controls_sit_over_the_picture_in_board_order(cx: &mut TestAppContext) {
    let s = setup(cx, Answer::Captions, true);
    let card = s.vcx.debug_bounds("file-card-V1").expect("player drawn");
    assert_eq!(card.size.width, themes::metrics::LAYOUT_CLIP_WIDTH);
    assert_eq!(card.size.height, themes::metrics::LAYOUT_CLIP_HEIGHT);
    let mut b = |sel: &'static str| s.vcx.debug_bounds(sel).unwrap_or_else(|| panic!("{sel}"));
    let (seek, play, mute, volume, captions, speed) = (
        b("clip-seek"),
        b("clip-play-pause"),
        b("clip-mute"),
        b("clip-volume"),
        b("clip-captions"),
        b("clip-speed"),
    );
    // Inside the player, over the bottom of the picture.
    for c in [seek, play, speed] {
        assert!(
            c.top() >= card.top() && c.bottom() <= card.bottom(),
            "{c:?} in {card:?}"
        );
    }
    assert!(
        seek.bottom() <= play.top(),
        "the seek bar is above the buttons"
    );
    assert!(play.right() <= mute.left() && mute.right() <= volume.left());
    assert!(volume.right() <= captions.left() && captions.right() <= speed.left());
    assert_eq!(play.size.height, themes::metrics::LAYOUT_ICON_TILE);
    // The played part has a thumb.
    assert!(s.vcx.debug_bounds("clip-seek-thumb").is_some());
}

#[gpui::test]
fn a_closed_clip_is_a_dark_player_with_a_play_button_and_chips(cx: &mut TestAppContext) {
    let s = setup(cx, Answer::Captions, false);
    let card = s.vcx.debug_bounds("file-card-V1").expect("player drawn");
    assert_eq!(card.size.height, themes::metrics::LAYOUT_CLIP_HEIGHT);
    let play = s.vcx.debug_bounds("clip-poster-play").expect("play button");
    assert_eq!(play.size.width, themes::metrics::SPACE_12);
    // Centred on the player.
    let (pc, cc) = (play.center(), card.center());
    assert!((pc.x - cc.x).abs() <= gpui::px(1.0) && (pc.y - cc.y).abs() <= gpui::px(1.0));
    let duration = s.vcx.debug_bounds("clip-duration").expect("duration chip");
    assert!(duration.right() <= card.right() && duration.bottom() <= card.bottom());
    assert!(s.vcx.debug_bounds("clip-captions-chip").is_some());
}

/// With captions on, the transcript lists every cue beside the clip; a click
/// on a line seeks there without also toggling playback.
#[gpui::test]
fn the_transcript_lists_the_cues_and_a_click_seeks(cx: &mut TestAppContext) {
    let s = setup(cx, Answer::Captions, true);
    assert!(
        s.vcx.debug_bounds("clip-transcript").is_none(),
        "captions off"
    );
    click(s.vcx, "clip-captions");
    redraw(s.vcx);
    assert!(s.vcx.debug_bounds("clip-transcript").is_some());
    assert!(
        s.vcx.debug_bounds("clip-transcript-line-1").is_some(),
        "both cues"
    );
    let before = calls(&s.log).len();
    click(s.vcx, "clip-transcript-line-1");
    let after = calls(&s.log)[before..].to_vec();
    assert!(after.contains(&"seek 10000".to_string()), "{after:?}");
    assert!(
        !after.iter().any(|c| c == "play" || c == "pause"),
        "the line does not toggle the card: {after:?}"
    );
}

#[gpui::test]
fn a_video_clip_offers_the_viewer_and_full_screen_after_speed(cx: &mut TestAppContext) {
    let s = setup(cx, Answer::Captions, true);
    let card = s.vcx.debug_bounds("file-card-V1").expect("player drawn");
    let mut b = |sel: &'static str| s.vcx.debug_bounds(sel).unwrap_or_else(|| panic!("{sel}"));
    let (speed, viewer, full) = (b("clip-speed"), b("clip-open-viewer"), b("clip-fullscreen"));
    assert!(speed.right() <= viewer.left() && viewer.right() <= full.left());
    assert!(full.right() <= card.right(), "inside the player");
    assert_eq!(viewer.size.height, themes::metrics::LAYOUT_ICON_TILE);
    assert!(
        s.vcx.debug_bounds("clip-pip").is_none(),
        "no picture in picture: the player has no layer to hand to the OS"
    );
}

#[gpui::test]
fn an_audio_clip_has_no_viewer_or_full_screen(cx: &mut TestAppContext) {
    let mut f = clip_file();
    f.kind = FileKind::Audio;
    f.mime = Arc::from("audio/mp4");
    let s = setup_with(cx, Answer::Captions, true, f);
    assert!(
        s.vcx.debug_bounds("clip-play-pause").is_some(),
        "controls drawn"
    );
    assert!(s.vcx.debug_bounds("clip-open-viewer").is_none());
    assert!(s.vcx.debug_bounds("clip-fullscreen").is_none());
}

fn audio_file() -> FileRef {
    let mut f = clip_file();
    f.kind = FileKind::Audio;
    f.mime = Arc::from("audio/mp4");
    f.name = Arc::from("voice.m4a");
    f
}

#[gpui::test]
fn an_audio_clip_bar_uses_the_length_the_player_reports(cx: &mut TestAppContext) {
    // A voice note has no `VideoInfo`: its length only comes from the player.
    let mut f = audio_file();
    f.video = Some(VideoInfo {
        mp4_low: Some(url("https://files.example/voice.m4a")),
        ..Default::default()
    });
    let s = setup_with(cx, Answer::Captions, true, f);
    click(s.vcx, "clip-seek");
    assert_eq!(
        calls(&s.log).last().unwrap(),
        "seek 21000",
        "the middle of the bar is the middle of the 42 s note"
    );
}

fn card_height(s: &mut Setup<'_>) -> gpui::Pixels {
    s.vcx
        .debug_bounds("file-card-V1")
        .expect("card drawn")
        .size
        .height
}

#[gpui::test]
fn an_audio_clip_is_a_compact_row_before_opening(cx: &mut TestAppContext) {
    let mut s = setup_with(cx, Answer::Captions, false, audio_file());
    assert!(s.vcx.debug_bounds("clip-poster-play").is_some());
    assert!(
        card_height(&mut s) < themes::metrics::LAYOUT_CLIP_HEIGHT / 3.0,
        "an audio poster has no picture area: {:?}",
        card_height(&mut s)
    );
}

#[gpui::test]
fn an_open_audio_clip_is_a_compact_player(cx: &mut TestAppContext) {
    let mut s = setup_with(cx, Answer::Captions, true, audio_file());
    assert!(s.vcx.debug_bounds("clip-seek").is_some());
    assert!(
        card_height(&mut s) < themes::metrics::LAYOUT_CLIP_HEIGHT / 2.0,
        "an open audio clip has no picture area: {:?}",
        card_height(&mut s)
    );
}

#[gpui::test]
fn a_video_clip_keeps_the_full_player_height(cx: &mut TestAppContext) {
    let mut s = setup(cx, Answer::Captions, false);
    assert_eq!(card_height(&mut s), themes::metrics::LAYOUT_CLIP_HEIGHT);
    let mut s = setup(cx, Answer::Captions, true);
    assert_eq!(card_height(&mut s), themes::metrics::LAYOUT_CLIP_HEIGHT);
}

#[gpui::test]
fn open_in_viewer_hands_the_clip_over_at_its_position(cx: &mut TestAppContext) {
    let s = setup(cx, Answer::Captions, true);
    // Seek to the middle (60 s clip), then open it in the viewer.
    click(s.vcx, "clip-seek");
    assert_eq!(calls(&s.log).last().unwrap(), "seek 30000");
    click(s.vcx, "clip-open-viewer");
    assert_eq!(
        s.opened.borrow().clone(),
        vec![("V1".to_string(), 30_000, true, false)]
    );
    // One decoder at a time: the card goes back to its poster.
    assert!(s.vcx.debug_bounds("clip-play-pause").is_none());
    assert!(s.vcx.debug_bounds("clip-poster-play").is_some());
}

#[gpui::test]
fn full_screen_on_the_card_opens_the_viewer_full_screen(cx: &mut TestAppContext) {
    let s = setup(cx, Answer::Captions, true);
    click(s.vcx, "clip-play-pause");
    click(s.vcx, "clip-fullscreen");
    assert_eq!(
        s.opened.borrow().clone(),
        vec![("V1".to_string(), 0, false, true)],
        "paused, and full screen"
    );
}

#[gpui::test]
fn a_viewer_that_cannot_open_leaves_the_clip_playing_on_its_card(cx: &mut TestAppContext) {
    let s = setup(cx, Answer::Captions, true);
    s.viewer_opens.set(false);
    click(s.vcx, "clip-seek");
    click(s.vcx, "clip-speed");
    click(s.vcx, "clip-speed-option-3");
    s.log.borrow_mut().0.clear();
    click(s.vcx, "clip-open-viewer");
    assert_eq!(s.opened.borrow().len(), 1, "the viewer was asked");
    // The card plays on from where it was, at its speed.
    assert!(
        s.vcx.debug_bounds("clip-play-pause").is_some(),
        "still open"
    );
    assert!(s.vcx.debug_bounds("clip-poster-play").is_none());
    let log = calls(&s.log);
    assert!(log.contains(&"play".to_string()), "{log:?}");
    assert!(log.contains(&"rate 1.5".to_string()), "{log:?}");
    assert_eq!(log.last().unwrap(), "seek 30000", "{log:?}");
    assert_eq!(s.log.borrow().1, 30_000);
}

const HOVER_BAR: &str = "message-hover-bar-1000.000001";

/// The hover bar of an attachment-only message never covers the player, in a
/// narrow column either, and the seek bar stays clickable while it shows
/// (PAR-163).
fn hover_bar_clears_the_player(cx: &mut TestAppContext, grouped: bool) {
    let s = setup_row(cx, Answer::Captions, true, audio_file(), "", grouped);
    s.vcx
        .simulate_resize(gpui::size(gpui::px(420.0), gpui::px(600.0)));
    redraw(s.vcx);
    let card = s.vcx.debug_bounds("file-card-V1").expect("the player");
    s.vcx
        .simulate_mouse_move(card.center(), None, Modifiers::none());
    common::rest(s.vcx);
    let bar = s.vcx.debug_bounds(HOVER_BAR).expect("the toolbar");
    let card = s.vcx.debug_bounds("file-card-V1").expect("the player");
    assert!(
        !bar.intersects(&card),
        "the toolbar {bar:?} covers the player {card:?}"
    );
    let seek = s.vcx.debug_bounds("clip-seek").expect("the seek bar");
    s.vcx.simulate_click(seek.center(), Modifiers::none());
    redraw(s.vcx);
    assert!(
        calls(&s.log).iter().any(|c| c.starts_with("seek ")),
        "the seek bar takes the click: {:?}",
        calls(&s.log)
    );
    assert!(
        s.vcx.debug_bounds(HOVER_BAR).is_some(),
        "with the bar shown"
    );
}

#[gpui::test]
fn the_toolbar_clears_a_player_in_a_grouped_row(cx: &mut TestAppContext) {
    hover_bar_clears_the_player(cx, true);
}

#[gpui::test]
fn the_toolbar_clears_a_player_under_a_header(cx: &mut TestAppContext) {
    hover_bar_clears_the_player(cx, false);
}

/// Video, image and file attachments stay clear of the toolbar too (PAR-163).
fn hover_bar_clears_the_card(cx: &mut TestAppContext, kind: FileKind, mime: &str) {
    let mut file = clip_file();
    if kind != FileKind::Video {
        file.kind = kind;
        file.mime = Arc::from(mime);
        file.video = None;
    }
    let s = setup_row(cx, Answer::Captions, false, file, "", true);
    s.vcx
        .simulate_resize(gpui::size(gpui::px(420.0), gpui::px(600.0)));
    redraw(s.vcx);
    let card = s.vcx.debug_bounds("file-card-V1").expect("the card");
    s.vcx
        .simulate_mouse_move(card.center(), None, Modifiers::none());
    common::rest(s.vcx);
    let bar = s.vcx.debug_bounds(HOVER_BAR).expect("the toolbar");
    let card = s.vcx.debug_bounds("file-card-V1").expect("the card");
    assert!(
        !bar.intersects(&card),
        "the toolbar {bar:?} covers the card {card:?}"
    );
}

#[gpui::test]
fn the_toolbar_clears_a_video_card(cx: &mut TestAppContext) {
    hover_bar_clears_the_card(cx, FileKind::Video, "video/mp4");
}

#[gpui::test]
fn the_toolbar_clears_an_image_card(cx: &mut TestAppContext) {
    hover_bar_clears_the_card(cx, FileKind::Image, "image/png");
}

#[gpui::test]
fn the_toolbar_clears_a_file_card(cx: &mut TestAppContext) {
    hover_bar_clears_the_card(cx, FileKind::Other, "application/zip");
}

/// The open clip, its message selected, with the Enter the app ships.
fn selected_clip(cx: &mut TestAppContext) -> (Setup<'_>, gpui::Entity<Timeline<Src>>) {
    use gpui::Focusable as _;
    let s = setup(cx, Answer::Captions, true);
    crate::common::bind_shipped_enter(s.vcx);
    let timeline = s.root.read_with(s.vcx, |r, _| r.timeline.clone());
    s.vcx
        .update(|w, cx| w.focus(&timeline.read(cx).focus_handle(cx), cx));
    timeline.update(s.vcx, |t, cx| t.select(Some(clip_msg()), cx));
    redraw(s.vcx);
    (s, timeline)
}

#[gpui::test]
fn the_speed_menu_is_opened_and_chosen_from_with_enter(cx: &mut TestAppContext) {
    use crate::common::{focus_named, press_enter};
    let (s, timeline) = selected_clip(cx);
    focus_named(s.vcx, |name| name.starts_with("Playback speed"));
    press_enter(s.vcx);
    redraw(s.vcx);
    assert!(s.vcx.debug_bounds("clip-speed-menu").is_some(), "opens");
    focus_named(s.vcx, |name| name.contains("1.5"));
    press_enter(s.vcx);
    redraw(s.vcx);
    assert_eq!(calls(&s.log), vec!["rate 1.5".to_string()]);
    assert!(s.vcx.debug_bounds("clip-speed-menu").is_none(), "closes");
    assert_eq!(
        timeline.read_with(s.vcx, |t, _| t.menu_open_for().cloned()),
        None
    );
}

#[gpui::test]
fn enter_on_a_focused_clip_card_toggles_playback(cx: &mut TestAppContext) {
    use crate::common::{focus_named, press_enter};
    let (s, timeline) = selected_clip(cx);
    // The clip is playing. The card has no accessible name; it is the tab stop
    // before the seek bar.
    focus_named(s.vcx, |name| name == "Position");
    s.vcx.update(|w, cx| w.focus_prev(cx));
    redraw(s.vcx);
    press_enter(s.vcx);
    assert_eq!(calls(&s.log), vec!["pause".to_string()]);
    assert_eq!(
        timeline.read_with(s.vcx, |t, _| t.menu_open_for().cloned()),
        None
    );
}

#[gpui::test]
fn a_space_press_on_a_focused_clip_card_toggles_playback_once(cx: &mut TestAppContext) {
    use crate::common::{focus_named, hold_key};
    let (s, _timeline) = selected_clip(cx);
    focus_named(s.vcx, |name| name == "Position");
    s.vcx.update(|w, cx| w.focus_prev(cx));
    redraw(s.vcx);
    hold_key(s.vcx, "space", 2);
    assert_eq!(calls(&s.log), vec!["pause".to_string()]);
}
