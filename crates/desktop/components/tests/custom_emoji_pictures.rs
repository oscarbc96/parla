//! Animated custom emoji in messages, reactions and the picker keep a picture
//! when motion is turned off and on, also when their frames do not all fit in
//! the image budget.

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use components::{EmojiPicker, PickerTab, Timeline, TimelineSource};
use domain::test_support::{cid, member, msg, uid};
use domain::{
    Block, Capabilities, ContentParser, ConversationId, CustomEmoji, EmojiRef, HistoryPage,
    ImageRef, Inline, Input, Member, Message, MessageId, MessageWindow, Reaction, RichText, UserId,
    WorkspaceState, reduce,
};
use futures::future::BoxFuture;
use gpui::{App, AppContext as _, TestAppContext, VisualTestContext, px, size};
use media::{ImageCache, ImageState, MediaError, MediaFetcher, Motion, set_motion};
use settings::{Clock, WorkspaceKey};

/// Emoji `0..12` are in the message, `12..24` are its reactions and the picker
/// lists `24..48`.
const EACH: u32 = 12;
const ALL: u32 = 4 * EACH;
/// Every still picture fits, the frames of every GIF do not.
const BUDGET: usize = 100 * 1024;

fn name(n: u32) -> String {
    format!("emoji{n:02}")
}

fn image(n: u32) -> ImageRef {
    ImageRef::Web(format!("https://example.invalid/{n}.gif").into())
}

fn custom(range: std::ops::Range<u32>) -> Vec<CustomEmoji> {
    range
        .map(|n| CustomEmoji {
            shortcode: name(n).into(),
            image: image(n),
        })
        .collect()
}

fn emoji(shortcode: &str) -> EmojiRef {
    EmojiRef {
        shortcode: shortcode.into(),
        unicode: None,
        skin_tone: None,
    }
}

fn gif() -> Vec<u8> {
    let frames = (0..30u8).map(|i| {
        let img = image::RgbaImage::from_pixel(8, 8, image::Rgba([i * 8, 0, 0, 255]));
        let delay = image::Delay::from_saturating_duration(Duration::from_millis(100));
        image::Frame::from_parts(img, 0, 0, delay)
    });
    let mut out = Vec::new();
    image::codecs::gif::GifEncoder::new(&mut out)
        .encode_frames(frames)
        .unwrap();
    out
}

/// Answers after a delay, as a network does.
struct Fetcher {
    calls: AtomicUsize,
    bytes: Vec<u8>,
    bg: gpui::BackgroundExecutor,
}

impl MediaFetcher for Fetcher {
    fn fetch(&self, _: &ImageRef, _: u64) -> BoxFuture<'static, Result<Vec<u8>, MediaError>> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        let (bytes, wait) = (self.bytes.clone(), self.bg.timer(Duration::from_millis(20)));
        Box::pin(async move {
            wait.await;
            Ok(bytes)
        })
    }
}

/// Every word of a message is a custom emoji.
struct Words;

impl ContentParser for Words {
    fn parse(&self, m: &Message) -> RichText {
        self.parse_text(&m.text)
    }

    fn parse_text(&self, text: &str) -> RichText {
        let words = text.split(' ').map(|w| Inline::Emoji(emoji(w))).collect();
        RichText {
            blocks: Arc::from(vec![Block::Paragraph(words)]),
        }
    }
}

struct Src {
    state: WorkspaceState,
    caps: Capabilities,
}

impl TimelineSource for Src {
    fn window(&self, c: &ConversationId) -> Option<&MessageWindow> {
        self.state.windows.get(c)
    }
    fn member(&self, u: &UserId) -> Option<&Member> {
        self.state.members.get(u)
    }
    fn self_user(&self) -> Option<&UserId> {
        None
    }
    fn capabilities(&self) -> &Capabilities {
        &self.caps
    }
    fn load_older(&mut self, _: ConversationId, _: &mut App) {}
    fn edit(&mut self, _: MessageId, _: String, _: &mut App) {}
    fn delete(&mut self, _: MessageId, _: &mut App) {}
    fn react(&mut self, _: MessageId, _: EmojiRef, _: bool, _: &mut App) {}
    fn custom_emoji(&self) -> Vec<CustomEmoji> {
        custom(0..2 * EACH)
    }
    fn content(&self) -> Arc<dyn ContentParser> {
        Arc::new(Words)
    }
}

fn run(cx: &mut TestAppContext, ms: u64) {
    for _ in 0..ms / 20 {
        cx.executor().advance_clock(Duration::from_millis(20));
        cx.run_until_parked();
    }
}

/// The emoji that have no picture to draw now.
fn missing(vcx: &mut VisualTestContext) -> Vec<u32> {
    vcx.update(|window, cx| {
        let side = px(themes::metrics::SPACE_7.as_f32());
        let (win, scale) = (window.window_handle().window_id(), window.scale_factor());
        (0..ALL)
            .filter(|n| {
                let state = media::with_image_cache(Some(win), cx, |c, cx| {
                    c.get(&image(*n), size(side, side), scale, cx)
                });
                !matches!(state, Some(ImageState::Ready(_)))
            })
            .collect()
    })
}

#[gpui::test]
fn emoji_in_messages_reactions_and_the_picker_keep_their_pictures(cx: &mut TestAppContext) {
    let fetcher = Arc::new(Fetcher {
        calls: AtomicUsize::new(0),
        bytes: gif(),
        bg: cx.executor(),
    });
    let cache = ImageCache::new(fetcher.clone(), std::path::PathBuf::new(), BUDGET);
    cx.update(|cx| {
        themes::init_default(cx);
        components::init(cx);
        cx.set_global(cache);
    });
    let mut state = WorkspaceState::new(WorkspaceKey::new("fake", "w1"), 1000);
    state.members.insert(uid("u2"), member("u2", "Bob"));
    let words: Vec<String> = (0..EACH).map(name).collect();
    let mut m = msg("C1", "1000.000001", &words.join(" "));
    m.reactions = (EACH..2 * EACH)
        .map(|n| Reaction {
            emoji: emoji(&name(n)),
            count: 1,
            users: Arc::from(vec![uid("u2")]),
            me: false,
        })
        .collect();
    reduce(
        &mut state,
        Input::HistoryLoaded {
            conversation: cid("C1"),
            page: HistoryPage {
                messages: vec![m],
                has_more: false,
                thread_read: None,
            },
        },
    );
    let src = cx.new(|_| Src {
        state,
        caps: Capabilities::default(),
    });
    cx.add_window_view(move |_, cx| Timeline::new(src, cid("C1"), Clock::H24, cx));
    run(cx, 100);
    assert_eq!(
        fetcher.calls.load(Ordering::SeqCst),
        2 * EACH as usize,
        "the message and its reactions draw their emoji"
    );
    let (_picker, vcx) = cx.add_window_view(|window, cx| {
        window.activate_window();
        let mut p = EmojiPicker::new(custom(2 * EACH..ALL), true, cx);
        p.select_tab(PickerTab::Custom, cx);
        p
    });
    for motion in [Motion::Live, Motion::Frozen, Motion::Live] {
        vcx.update(|_, cx| {
            set_motion(cx, motion);
            cx.refresh_windows();
        });
        run(vcx, 8000);
        let before = fetcher.calls.load(Ordering::SeqCst);
        assert!(before >= ALL as usize, "the picker draws its emoji");
        run(vcx, 1000);
        let again = fetcher.calls.load(Ordering::SeqCst) - before;
        assert_eq!(again, 0, "pictures on screen are loaded again");
        assert_eq!(missing(vcx), Vec::<u32>::new(), "emoji without a picture");
    }
}
