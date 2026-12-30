//! When a frame was on its way to the display, for the latency scenarios.
//!
//! GPUI runs `on_next_frame` callbacks before it draws the frame, so a time
//! taken in one leaves out the layout, the paint and the present. The root
//! view answers [`await_present`] while it renders, with an effect GPUI runs
//! once the update that drew and presented the frame ends.

use std::cell::{Cell, RefCell};
use std::time::{Duration, Instant};

use domain::{ConversationId, MessageTs};
use gpui::App;

/// What the message list held when the frame was drawn: the conversation and
/// its newest message. `None` while there are no messages to show.
pub type Shown = Option<(ConversationId, MessageTs)>;

/// A frame that was drawn and presented.
#[derive(Clone, Debug)]
pub struct Presented {
    /// When the present returned: the frame is handed to the display, which
    /// shows it at its next refresh.
    pub at: Instant,
    pub shown: Shown,
}

type Waiter = Box<dyn FnOnce(Presented)>;

// Frames are drawn on one thread; tests each have their own.
thread_local! {
    static WAITERS: RefCell<Vec<Waiter>> = const { RefCell::new(Vec::new()) };
    static DRAW_DELAY: Cell<Duration> = const { Cell::new(Duration::ZERO) };
    static LAST_SHOWN: RefCell<Shown> = const { RefCell::new(None) };
}

/// Calls `f` once the next frame that renders the root view is presented.
pub fn await_present(f: impl FnOnce(Presented) + 'static) {
    WAITERS.with_borrow_mut(|w| w.push(Box::new(f)));
}

/// Whether [`note_shown`] has someone to tell.
pub fn present_awaited() -> bool {
    WAITERS.with_borrow(|w| !w.is_empty())
}

/// Makes every awaited frame that shows something new take this much longer
/// to draw, to prove that a timer counts the draw.
pub fn set_draw_delay(delay: Duration) {
    DRAW_DELAY.set(delay);
}

/// Called by the root view while it renders a frame someone awaits.
pub fn note_shown(shown: Shown, cx: &mut App) {
    let waiters = WAITERS.take();
    if LAST_SHOWN.with_borrow(|last| *last != shown) {
        LAST_SHOWN.set(shown.clone());
        // Busy, not asleep: a sleep can last much longer than asked.
        let start = Instant::now();
        while start.elapsed() < DRAW_DELAY.get() {
            std::hint::spin_loop();
        }
    }
    cx.defer(move |_| {
        let at = Instant::now();
        for f in waiters {
            f(Presented {
                at,
                shown: shown.clone(),
            });
        }
    });
}
