//! Opens the demo workspace (`PARLA_FIXTURE=demo`) on the view a product
//! screenshot needs. Compiled only with the `fixture` feature.

use std::sync::{Arc, OnceLock};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use calls::frames::{TileKey, VideoFrame, VideoFrames, VideoKind};
use calls::native::{CallEvent, CallEvents, EventSender, Participant, RemoteVideo};
use components::LiveCallSource as _;
use domain::test_support::{cid, demo};
use domain::{NativeCallJoin, ProviderEvent};
use gpui::{App, Pixels, Size, WindowHandle, px, size};

use crate::call_manager::{
    CallDevices, CallManager, CallManagerHandle, NativeEngine, NativeHandle,
};
use crate::root_view::{Phase, RootView};

/// Environment variable naming the view: `conversation` (the default),
/// `thread`, `switcher`, `search` or `call`.
const VIEW: &str = "PARLA_DEMO_VIEW";

/// Wide enough for the sidebar, a conversation and a side panel together.
const WINDOW: Size<Pixels> = size(
    px(1360.), // design: allow the size of a product screenshot, not of a UI element
    px(860.),  // design: allow the size of a product screenshot, not of a UI element
);

/// How often, and how many times, the workspace is checked while it loads.
const WAIT: Duration = Duration::from_millis(50);
const TRIES: usize = 200;

/// The time the demo is seen at: when this process first asked.
pub fn now() -> u64 {
    static NOW: OnceLock<u64> = OnceLock::new();
    *NOW.get_or_init(|| {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_secs())
    })
}

/// Shows the view once the workspace has loaded.
pub fn open(window: WindowHandle<RootView>, cx: &mut App) {
    if let Err(error) = window.update(cx, |_, window, _| window.resize(WINDOW)) {
        crate::log::info(&format!("could not size the demo window: {error:#}"));
    }
    // Calls in the demo never reach a device or the network.
    if let Some(calls) = cx.try_global::<CallManagerHandle>().map(|h| h.0.clone()) {
        calls.update(cx, |m, _| m.set_native_engine(Some(Arc::new(DemoEngine))));
    }
    cx.spawn(async move |cx| {
        let conversation = cid(demo::CONVERSATION);
        for step in [select as Step, show, show_call] {
            for _ in 0..TRIES {
                let done =
                    window.update(cx, |root, window, cx| step(root, &conversation, window, cx));
                match done {
                    Ok(true) => break,
                    Ok(false) => cx.background_executor().timer(WAIT).await,
                    Err(_) => return,
                }
            }
        }
        crate::log::info("demo view shown");
    })
    .detach();
}

type Step = fn(
    &mut RootView,
    &domain::ConversationId,
    &mut gpui::Window,
    &mut gpui::Context<RootView>,
) -> bool;

/// Opens the conversation once the workspace knows it.
fn select(
    root: &mut RootView,
    conversation: &domain::ConversationId,
    _: &mut gpui::Window,
    cx: &mut gpui::Context<RootView>,
) -> bool {
    if *root.phase() != Phase::Ready {
        return false;
    }
    let Some(session) = root.session().cloned() else {
        return false;
    };
    let known = session
        .read(cx)
        .state()
        .conversations
        .contains_key(conversation);
    if known {
        session.update(cx, |s, cx| s.open(conversation.clone(), cx));
    }
    known
}

/// Opens the asked view once the conversation is on screen.
fn show(
    root: &mut RootView,
    conversation: &domain::ConversationId,
    window: &mut gpui::Window,
    cx: &mut gpui::Context<RootView>,
) -> bool {
    if root.shown_conversation() != Some(conversation) {
        return false;
    }
    match std::env::var(VIEW).as_deref() {
        Ok("thread") => root.open_thread_panel(demo::thread_root(now()), window, cx),
        Ok("switcher") => root.open_quick_switcher(window, cx),
        Ok("search") => {
            root.open_search(window, cx);
            if let Some(panel) = root.search_panel().cloned() {
                panel.update(cx, |p, cx| p.set_query(demo::SEARCH, cx));
            }
        }
        Ok("call") => {
            let Some(provider) = crate::providers::fixture_provider() else {
                return false;
            };
            provider.push(ProviderEvent::LiveCallUpdated(demo::live_call(now())));
        }
        _ => {}
    }
    true
}

/// Joins the running call and opens its window (the `call` view only).
fn show_call(
    root: &mut RootView,
    conversation: &domain::ConversationId,
    _: &mut gpui::Window,
    cx: &mut gpui::Context<RootView>,
) -> bool {
    if std::env::var(VIEW).as_deref() != Ok("call") {
        return true;
    }
    let (Some(session), Some(calls)) = (
        root.session().cloned(),
        cx.try_global::<CallManagerHandle>().map(|h| h.0.clone()),
    ) else {
        return false;
    };
    if !session
        .read(cx)
        .state()
        .live_calls
        .contains_key(conversation)
    {
        return false;
    }
    if calls.read(cx).video_window().is_some() {
        return true;
    }
    session.update(cx, |s, cx| s.join_live_call(conversation.clone(), cx));
    cx.defer(CallManager::show_window);
    false
}

/// The picture shared in the call: an invented design, drawn from
/// `demo/shared-screen.html`.
const SHARED_SCREEN: &[u8] = include_bytes!("demo/shared-screen.png");

/// How often the shared picture is sent.
const FRAME: Duration = Duration::from_millis(500);

/// Plays the call of [`demo::live_call`]: its people, one of them speaking and
/// one sharing a still picture.
struct DemoEngine;

struct DemoHandle {
    frames: Arc<VideoFrames>,
    events: EventSender,
}

impl NativeHandle for DemoHandle {
    fn mute(&self, muted: bool) {
        self.events.send(CallEvent::Muted(muted));
    }
    fn reopen(&self, _: &CallDevices, _: bool, _: bool) {}
    fn leave(self: Box<Self>) {}
    fn video(&self) -> bool {
        true
    }
    fn frames(&self) -> Option<Arc<VideoFrames>> {
        Some(self.frames.clone())
    }
}

impl NativeEngine for DemoEngine {
    fn join(&self, join: NativeCallJoin, _: &CallDevices) -> (Box<dyn NativeHandle>, CallEvents) {
        let (events, received) = calls::native::call_events();
        let mut people = vec![Participant {
            attendee_id: join.attendee_id.to_string(),
            external_user_id: join.external_user_id.to_string(),
            ..Participant::default()
        }];
        people.extend(
            demo::live_call(now())
                .participants
                .iter()
                .map(|user| Participant {
                    attendee_id: attendee(&user.0),
                    external_user_id: user.0.to_string(),
                    muted: *user.0 == *"jonas",
                    ..Participant::default()
                }),
        );
        let screen = TileKey::new(attendee(demo::CALL_SHARER), VideoKind::Screen);
        for event in [
            CallEvent::Live,
            CallEvent::Participants(people),
            CallEvent::Speaking(vec![attendee(demo::CALL_SHARER)]),
            CallEvent::ScreenShare(true),
            CallEvent::VideoStreams(vec![RemoteVideo {
                key: screen.clone(),
                external_user_id: demo::CALL_SHARER.to_string(),
            }]),
        ] {
            events.send(event);
        }
        let frames = Arc::new(VideoFrames::default());
        // Like a real video thread, it sends for as long as the call lasts: a
        // window that opens later starts with no picture.
        let sending = Arc::downgrade(&frames);
        std::thread::spawn(move || {
            let Some(picture) = shared_screen() else {
                return;
            };
            while let Some(frames) = sending.upgrade() {
                if frames.wants(&screen) {
                    frames.put(&screen, picture.clone());
                }
                drop(frames);
                std::thread::sleep(FRAME);
            }
        });
        (Box::new(DemoHandle { frames, events }), received)
    }
}

fn attendee(user: &str) -> String {
    format!("attendee-{user}")
}

fn shared_screen() -> Option<VideoFrame> {
    let picture = image::load_from_memory(SHARED_SCREEN).ok()?.into_rgba8();
    let (width, height) = picture.dimensions();
    let mut bgra = picture.into_raw();
    for pixel in bgra.as_chunks_mut::<4>().0 {
        pixel.swap(0, 2);
    }
    Some(VideoFrame {
        width,
        height,
        bgra,
    })
}
