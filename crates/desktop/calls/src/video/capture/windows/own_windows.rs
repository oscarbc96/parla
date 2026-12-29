//! Parla's own windows, left out of a display or region capture.
//!
//! Windows.Graphics.Capture has no list of windows to leave out, so the
//! windows themselves are marked `WDA_EXCLUDEFROMCAPTURE`. That hides them
//! from every capture tool, so it is on only while a share needs it: the
//! last [`Hiding`] to go puts back every window this module changed.
//!
//! There is no hook for "a window of ours opened" (menus and system dialogs
//! included), and none is needed: a window that shows makes a new frame, so
//! [`Hiding::clean`] looks before each frame is sent and drops the ones that
//! may still hold a window it just hid.

use std::sync::{Mutex, MutexGuard, PoisonError};

use windows::Win32::Foundation::{HWND, LPARAM};
use windows::Win32::Graphics::Dwm::DwmFlush;
use windows::Win32::System::Performance::{QueryPerformanceCounter, QueryPerformanceFrequency};
use windows::Win32::UI::WindowsAndMessaging::{
    EnumWindows, GetWindowDisplayAffinity, IsWindowVisible, SetWindowDisplayAffinity,
    WDA_EXCLUDEFROMCAPTURE, WDA_NONE,
};
use windows::core::BOOL;

use super::enumerate::{is_cloaked, window_from_id, window_pid};

/// Windows did not hide a window that is on the screen.
#[derive(Debug, PartialEq, Eq)]
pub(super) struct Refused;

/// What this needs from the system; the tests answer in its place.
trait System {
    /// This process's top-level windows that a capture can still see,
    /// whether they show now or not.
    fn capturable(&self) -> Vec<u32>;
    fn on_screen(&self, window: u32) -> bool;
    /// Hides `window` from captures or shows it again; false when refused.
    fn set_hidden(&self, window: u32, hidden: bool) -> bool;
    /// Still a window of this process (ids are reused).
    fn exists(&self, window: u32) -> bool;
    /// Waits until the screen was drawn with the changes made so far.
    fn flush(&self);
    /// The clock of the frames' timestamps, microseconds.
    fn now_us(&self) -> u64;
}

/// The windows hidden for the shares that run now.
struct Hidden {
    shares: usize,
    windows: Vec<u32>,
    /// Frames drawn before this may show a window hidden since.
    clean_from_us: u64,
}

impl Hidden {
    const fn new() -> Self {
        Self {
            shares: 0,
            windows: Vec::new(),
            clean_from_us: 0,
        }
    }

    fn enter(&mut self, system: &impl System) -> Result<(), Refused> {
        self.shares += 1;
        let hidden = self.hide_new(system);
        if hidden.is_err() {
            self.leave(system);
        }
        hidden
    }

    fn leave(&mut self, system: &impl System) {
        self.shares = self.shares.saturating_sub(1);
        if self.shares == 0 {
            for window in self.windows.drain(..) {
                if system.exists(window) {
                    system.set_hidden(window, false);
                }
            }
        }
    }

    /// Whether a frame drawn at `stamp_us` shows no window of ours.
    fn clean(&mut self, system: &impl System, stamp_us: u64) -> Result<bool, Refused> {
        // A last frame of a share that already ended: hiding a window now
        // would leave nobody to show it again.
        if self.shares == 0 {
            return Ok(false);
        }
        self.hide_new(system)?;
        Ok(stamp_us >= self.clean_from_us)
    }

    fn hide_new(&mut self, system: &impl System) -> Result<(), Refused> {
        let (mut showed, mut refused) = (false, false);
        for window in system.capturable() {
            let on_screen = system.on_screen(window);
            if system.set_hidden(window, true) {
                self.windows.retain(|w| *w != window && system.exists(*w));
                self.windows.push(window);
                showed |= on_screen;
            } else {
                // One that is not on the screen, or just closed, shows
                // nothing; it is tried again before the next frame.
                refused |= system.on_screen(window);
            }
        }
        if refused {
            return Err(Refused);
        }
        if showed {
            system.flush();
            self.clean_from_us = system.now_us();
        }
        Ok(())
    }
}

struct Desktop;

unsafe extern "system" fn collect(hwnd: HWND, out: LPARAM) -> BOOL {
    // SAFETY: `out` is the `&mut Vec` passed to `EnumWindows` below.
    let windows = unsafe { &mut *(out.0 as *mut Vec<u32>) };
    if window_pid(hwnd) == Some(std::process::id()) {
        let mut affinity = WDA_NONE.0;
        // SAFETY: a writable u32. A failed query leaves "not hidden".
        let _ = unsafe { GetWindowDisplayAffinity(hwnd, &mut affinity) };
        // Hidden already, by this module or by its owner (the region frame).
        if affinity == WDA_NONE.0 {
            windows.push(hwnd.0 as usize as u32);
        }
    }
    BOOL::from(true)
}

impl System for Desktop {
    fn capturable(&self) -> Vec<u32> {
        let mut windows: Vec<u32> = Vec::new();
        // SAFETY: the callback only runs during this call and `windows`
        // outlives it.
        let _ = unsafe {
            EnumWindows(
                Some(collect),
                LPARAM(&mut windows as *mut Vec<u32> as isize),
            )
        };
        windows
    }

    fn on_screen(&self, window: u32) -> bool {
        let hwnd = window_from_id(window);
        // SAFETY: a plain query, false for a window that is gone.
        unsafe { IsWindowVisible(hwnd) }.as_bool() && !is_cloaked(hwnd)
    }

    fn set_hidden(&self, window: u32, hidden: bool) -> bool {
        let affinity = if hidden {
            WDA_EXCLUDEFROMCAPTURE
        } else {
            WDA_NONE
        };
        // SAFETY: a plain call on a window handle of this process.
        unsafe { SetWindowDisplayAffinity(window_from_id(window), affinity) }.is_ok()
    }

    fn exists(&self, window: u32) -> bool {
        window_pid(window_from_id(window)) == Some(std::process::id())
    }

    fn flush(&self) {
        // SAFETY: only waits for the next composition.
        let _ = unsafe { DwmFlush() };
    }

    fn now_us(&self) -> u64 {
        let (mut count, mut per_second) = (0i64, 0i64);
        // SAFETY: writable i64s; neither call fails on a supported Windows.
        unsafe {
            let _ = QueryPerformanceCounter(&mut count);
            let _ = QueryPerformanceFrequency(&mut per_second);
        }
        (i128::from(count) * 1_000_000 / i128::from(per_second.max(1))) as u64
    }
}

/// Shares can overlap (one replaces another), so they count together.
static HIDDEN: Mutex<Hidden> = Mutex::new(Hidden::new());

fn hidden() -> MutexGuard<'static, Hidden> {
    HIDDEN.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Parla's windows stay out of captures while this lives.
pub(super) struct Hiding(());

impl Hiding {
    pub(super) fn start() -> Result<Self, Refused> {
        hidden().enter(&Desktop).map(|()| Self(()))
    }

    /// Whether a frame drawn at `stamp_us` shows none of Parla's windows;
    /// hides the ones that opened since. A frame that is not clean, or came
    /// with a refusal, must not be sent.
    pub(super) fn clean(stamp_us: u64) -> Result<bool, Refused> {
        hidden().clean(&Desktop, stamp_us)
    }
}

impl Drop for Hiding {
    fn drop(&mut self) {
        hidden().leave(&Desktop);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::{Cell, RefCell};
    use std::collections::BTreeMap;

    #[derive(Clone, Copy, Default)]
    struct Win {
        off_screen: bool,
        refuses: bool,
        hidden: bool,
    }

    #[derive(Default)]
    struct Fake {
        windows: RefCell<BTreeMap<u32, Win>>,
        clock: Cell<u64>,
    }

    impl Fake {
        fn with(windows: &[(u32, Win)]) -> Self {
            Self {
                windows: RefCell::new(windows.iter().copied().collect()),
                clock: Cell::new(100),
            }
        }

        fn open(&self, id: u32, win: Win) {
            self.windows.borrow_mut().insert(id, win);
        }

        fn hidden(&self) -> Vec<u32> {
            let windows = self.windows.borrow();
            let hidden = windows.iter().filter(|(_, w)| w.hidden);
            hidden.map(|(id, _)| *id).collect()
        }
    }

    impl System for Fake {
        fn capturable(&self) -> Vec<u32> {
            let windows = self.windows.borrow();
            let seen = windows.iter().filter(|(_, w)| !w.hidden);
            seen.map(|(id, _)| *id).collect()
        }
        fn on_screen(&self, id: u32) -> bool {
            self.windows
                .borrow()
                .get(&id)
                .is_some_and(|w| !w.off_screen)
        }
        fn set_hidden(&self, id: u32, hidden: bool) -> bool {
            match self.windows.borrow_mut().get_mut(&id) {
                Some(w) if !w.refuses => {
                    w.hidden = hidden;
                    true
                }
                _ => false,
            }
        }
        fn exists(&self, id: u32) -> bool {
            self.windows.borrow().contains_key(&id)
        }
        fn flush(&self) {
            self.clock.set(self.clock.get() + 10);
        }
        fn now_us(&self) -> u64 {
            self.clock.get()
        }
    }

    const SHOWN: Win = Win {
        off_screen: false,
        refuses: false,
        hidden: false,
    };
    const STUBBORN: Win = Win {
        refuses: true,
        ..SHOWN
    };

    #[test]
    fn the_last_share_shows_only_the_windows_it_hid() {
        // Window 2 hides itself, as the region frame does.
        let own = Win {
            hidden: true,
            ..SHOWN
        };
        let fake = Fake::with(&[(1, SHOWN), (2, own)]);
        let mut state = Hidden::new();
        state.enter(&fake).unwrap();
        state.enter(&fake).unwrap();
        assert_eq!(fake.hidden(), [1, 2]);
        state.leave(&fake);
        assert_eq!(fake.hidden(), [1, 2], "one share still runs");
        state.leave(&fake);
        assert_eq!(fake.hidden(), [2]);
    }

    #[test]
    fn a_window_opened_during_the_share_is_hidden_and_its_frames_dropped() {
        let fake = Fake::with(&[(1, SHOWN)]);
        let mut state = Hidden::new();
        state.enter(&fake).unwrap();
        assert_eq!(state.clean(&fake, 111), Ok(true));
        fake.open(3, SHOWN);
        assert_eq!(state.clean(&fake, 112), Ok(false), "it may show window 3");
        assert_eq!(fake.hidden(), [1, 3]);
        assert_eq!(state.clean(&fake, 119), Ok(false), "drawn before the flush");
        assert_eq!(state.clean(&fake, 120), Ok(true));
        state.leave(&fake);
        assert!(fake.hidden().is_empty());
    }

    #[test]
    fn a_refusal_at_the_start_puts_every_window_back() {
        let fake = Fake::with(&[(1, SHOWN), (2, STUBBORN), (3, SHOWN)]);
        let mut state = Hidden::new();
        assert_eq!(state.enter(&fake), Err(Refused));
        assert!(fake.hidden().is_empty());
        assert_eq!(state.shares, 0);
    }

    #[test]
    fn a_refusal_during_the_share_is_an_answer_to_every_frame() {
        let fake = Fake::with(&[(1, SHOWN)]);
        let mut state = Hidden::new();
        state.enter(&fake).unwrap();
        fake.open(2, STUBBORN);
        assert_eq!(state.clean(&fake, 200), Err(Refused));
        assert_eq!(state.clean(&fake, 300), Err(Refused));
        state.leave(&fake);
        assert!(fake.hidden().is_empty());
    }

    #[test]
    fn a_window_that_does_not_show_cannot_refuse() {
        let stubborn = Win {
            off_screen: true,
            ..STUBBORN
        };
        let fake = Fake::with(&[(1, stubborn)]);
        let mut state = Hidden::new();
        state.enter(&fake).unwrap();
        assert_eq!(state.clean(&fake, 100), Ok(true));
        fake.open(1, STUBBORN);
        assert_eq!(state.clean(&fake, 101), Err(Refused), "now it shows");
    }

    #[test]
    fn a_late_frame_hides_nothing_once_the_share_is_over() {
        let fake = Fake::with(&[]);
        let mut state = Hidden::new();
        state.enter(&fake).unwrap();
        state.leave(&fake);
        fake.open(1, SHOWN);
        assert_eq!(state.clean(&fake, 500), Ok(false));
        assert!(fake.hidden().is_empty());
    }
}
