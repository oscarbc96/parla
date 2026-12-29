//! Shares of a real display with real windows of this process on it: what
//! the encoder gets, and how the windows are left. These need a desktop (the
//! Windows CI runner has one) and no permission.

use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, mpsc};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::Graphics::Gdi::CreateSolidBrush;
use windows::Win32::System::Threading::GetCurrentThreadId;
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DispatchMessageW, GetMessageW, GetWindowDisplayAffinity, MSG,
    PostThreadMessageW, RegisterClassW, WDA_EXCLUDEFROMCAPTURE, WDA_NONE, WM_QUIT, WNDCLASSW,
    WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP, WS_VISIBLE,
};
use windows::core::w;

use super::super::{RegionRect, ScreenTarget};
use super::enumerate::{primary_display_id, window_from_id};
use crate::video::codec::{EncoderSettings, FakeCodecs, VideoCodecs, VideoDecoder, VideoEncoder};
use crate::video::{EncodedVideo, I420Frame, SenderEvent, VideoError, VideoInput, VideoSender};

const WAIT: Duration = Duration::from_secs(10);

/// One display: the tests of this file take turns, also across processes
/// (nextest runs each in its own). Held until dropped.
fn turn() -> std::fs::File {
    let path = std::env::temp_dir().join("parla-own-windows-test.lock");
    let file = std::fs::File::create(path).expect("the lock file");
    file.lock().expect("a turn on the display");
    file
}

unsafe extern "system" fn proc(hwnd: HWND, msg: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    // SAFETY: forwards what the system passed.
    unsafe { DefWindowProcW(hwnd, msg, w, l) }
}

/// A visible magenta window at the display's top left, on its own thread as
/// Parla's windows are on theirs; gone when dropped.
struct TestWindow {
    id: u32,
    thread_id: u32,
    thread: Option<JoinHandle<()>>,
}

impl TestWindow {
    fn open() -> Self {
        let (tx, rx) = mpsc::channel();
        let thread = std::thread::spawn(move || {
            // SAFETY: a class with a valid procedure, a window of it, and
            // this thread's own message loop.
            unsafe {
                let class = WNDCLASSW {
                    lpfnWndProc: Some(proc),
                    hbrBackground: CreateSolidBrush(COLORREF(0x00FF_00FF)),
                    lpszClassName: w!("ParlaOwnWindowTest"),
                    ..Default::default()
                };
                // Zero when an earlier window registered it.
                RegisterClassW(&class);
                let hwnd = CreateWindowExW(
                    WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
                    class.lpszClassName,
                    w!("Parla test"),
                    WS_POPUP | WS_VISIBLE,
                    0,
                    0,
                    400,
                    300,
                    None,
                    None,
                    None,
                    None,
                )
                .expect("a window");
                let _ = tx.send((hwnd.0 as usize as u32, GetCurrentThreadId()));
                let mut msg = MSG::default();
                while GetMessageW(&mut msg, None, 0, 0).0 > 0 {
                    DispatchMessageW(&msg);
                }
            }
        });
        let (id, thread_id) = rx.recv_timeout(WAIT).expect("the window opens");
        Self {
            id,
            thread_id,
            thread: Some(thread),
        }
    }

    fn affinity(&self) -> u32 {
        let mut affinity = u32::MAX;
        // SAFETY: a writable u32.
        unsafe { GetWindowDisplayAffinity(window_from_id(self.id), &mut affinity) }
            .expect("the window's affinity");
        affinity
    }

    fn hidden(&self) -> bool {
        self.affinity() == WDA_EXCLUDEFROMCAPTURE.0
    }

    fn normal(&self) -> bool {
        self.affinity() == WDA_NONE.0
    }
}

impl Drop for TestWindow {
    fn drop(&mut self) {
        // SAFETY: ends the thread's loop; its windows go with it.
        let _ = unsafe { PostThreadMessageW(self.thread_id, WM_QUIT, WPARAM(0), LPARAM(0)) };
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

/// What reached the encoder.
#[derive(Default)]
struct Seen {
    frames: AtomicUsize,
    /// A frame showed a test window.
    window: AtomicBool,
}

struct Watch(Arc<Seen>);
struct WatchEncoder(Box<dyn VideoEncoder>, Arc<Seen>);

impl VideoCodecs for Watch {
    fn encoder(&self, settings: EncoderSettings) -> Result<Box<dyn VideoEncoder>, VideoError> {
        Ok(Box::new(WatchEncoder(
            FakeCodecs.encoder(settings)?,
            self.0.clone(),
        )))
    }

    fn decoder(&self) -> Result<Box<dyn VideoDecoder>, VideoError> {
        FakeCodecs.decoder()
    }
}

impl VideoEncoder for WatchEncoder {
    fn encode(
        &mut self,
        frame: &I420Frame,
        timestamp_us: u64,
        keyframe: bool,
    ) -> Result<Option<EncodedVideo>, VideoError> {
        // Magenta is far out in both chroma planes; nothing else on a plain
        // desktop is, and a stray icon has fewer pixels than this.
        let magenta = frame
            .u()
            .iter()
            .zip(frame.v())
            .filter(|(u, v)| **u > 180 && **v > 180)
            .count();
        if magenta > 1000 {
            self.1.window.store(true, Ordering::SeqCst);
        }
        self.1.frames.fetch_add(1, Ordering::SeqCst);
        self.0.encode(frame, timestamp_us, keyframe)
    }

    fn set_bitrate_kbps(&mut self, kbps: u32) -> Result<(), VideoError> {
        self.0.set_bitrate_kbps(kbps)
    }
}

/// A running share, as a call starts one.
struct Share {
    sender: VideoSender,
    events: mpsc::Receiver<SenderEvent>,
    seen: Arc<Seen>,
}

impl Share {
    fn start(target: ScreenTarget, include_own_windows: bool) -> Self {
        let seen = Arc::new(Seen::default());
        let (tx, events) = mpsc::sync_channel(256);
        let sender = VideoSender::start(
            VideoInput::screen(target, false, include_own_windows, None, None),
            Arc::new(Watch(seen.clone())),
            None,
            Box::new(move |event| {
                let _ = tx.try_send(event);
            }),
        )
        .expect("the share starts");
        let share = Self {
            sender,
            events,
            seen,
        };
        share.until("a first frame", |s| s.frames() > 0);
        share
    }

    fn frames(&self) -> usize {
        self.seen.frames.load(Ordering::SeqCst)
    }

    fn showed_window(&self) -> bool {
        self.seen.window.load(Ordering::SeqCst)
    }

    /// Waits for `done`, failing the test when the share fails first.
    fn until(&self, what: &str, done: impl Fn(&Self) -> bool) {
        let deadline = Instant::now() + WAIT;
        while !done(self) {
            assert!(Instant::now() < deadline, "no {what}");
            if let Ok(SenderEvent::Failed(e)) = self.events.recv_timeout(Duration::from_millis(20))
            {
                panic!("the share failed waiting for {what}: {e}");
            }
        }
    }

    fn stop(self) {
        assert!(self.sender.stop_within(WAIT), "the share stops");
    }
}

fn region() -> ScreenTarget {
    ScreenTarget::Region {
        display: primary_display_id(),
        rect: RegionRect {
            x: 0,
            y: 0,
            width: 480,
            height: 360,
        },
    }
}

fn hides_own_windows(target: ScreenTarget) {
    let _turn = turn();
    let first = TestWindow::open();
    let share = Share::start(target, false);
    assert!(first.hidden(), "open before the share");
    let second = TestWindow::open();
    share.until("hiding of a window opened during the share", |_| {
        second.hidden()
    });
    // Give the next frames time to come.
    std::thread::sleep(Duration::from_secs(1));
    assert!(!share.showed_window(), "a frame showed a Parla window");
    share.stop();
    assert!(first.normal() && second.normal(), "shown again at the end");
}

#[test]
fn a_display_share_hides_parlas_windows_until_it_stops() {
    hides_own_windows(ScreenTarget::Display(primary_display_id()));
}

#[test]
fn a_region_share_hides_parlas_windows_until_it_stops() {
    hides_own_windows(region());
}

#[test]
fn a_share_with_the_option_off_shows_parlas_windows() {
    let _turn = turn();
    let window = TestWindow::open();
    for target in [ScreenTarget::Display(primary_display_id()), region()] {
        let share = Share::start(target, true);
        share.until("frame with the window", Share::showed_window);
        assert!(window.normal(), "left alone");
        share.stop();
        assert!(window.normal());
    }
}
