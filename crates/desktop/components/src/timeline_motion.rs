//! Motion of the timeline's rows and of the jump-to-latest pill
//! (`docs/design/motion.md`). The state is per row; a running one asks for the
//! next frame while the timeline draws it, and once it is over the row is a
//! plain row again. Nothing here runs a timer.

use std::cell::Cell;
use std::collections::HashMap;
use std::time::Duration;

use domain::timeline::RowKey;
use gpui::{
    AnyElement, App, Bounds, Element, ElementId, GlobalElementId, InspectorElementId, IntoElement,
    LayoutId, Pixels, Window, point, px,
};
use themes::metrics::{duration_base, duration_fast};
use web_time::Instant;

/// What of a row animates.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RowPart {
    /// The row fades in and rises: you sent it, or it just arrived.
    Enter,
    /// The row fades from dimmed to full: the send was confirmed.
    Confirm,
    /// The "Not sent" line fades in.
    Failed,
    /// The "New" divider above the row fades in.
    Divider,
}

const PARTS: usize = 4;

impl RowPart {
    fn duration(self) -> Duration {
        match self {
            RowPart::Enter | RowPart::Divider => duration_base(),
            RowPart::Confirm | RowPart::Failed => duration_fast(),
        }
    }
}

/// Rows animating at once; more than a screen never do.
const MAX_ROWS: usize = 32;

/// One run of one animation, from the state change that started it.
pub(crate) struct Run {
    at: Instant,
    duration: Duration,
    drawn: Cell<f32>,
}

impl Run {
    pub(crate) fn new(duration: Duration, cx: &App) -> Self {
        Self {
            at: cx.background_executor().now(),
            duration,
            drawn: Cell::new(0.0),
        }
    }

    pub(crate) fn done(&self, cx: &App) -> bool {
        cx.background_executor().now().duration_since(self.at) >= self.duration
    }

    /// The eased progress to draw now, asking for the next frame while it
    /// runs. Call from the render of the view that draws it.
    pub(crate) fn sample(&self, window: &mut Window, cx: &App) -> f32 {
        let elapsed = cx.background_executor().now().duration_since(self.at);
        let t = (elapsed.as_secs_f32() / self.duration.as_secs_f32()).min(1.0);
        let eased = if t >= 1.0 || crate::motion::still(cx) {
            1.0
        } else {
            window.request_animation_frame();
            // The curve's solver leaves float noise at the start.
            if t > 0.0 {
                (crate::motion::enter().easing)(t)
            } else {
                0.0
            }
        };
        self.drawn.set(eased);
        eased
    }

    pub(crate) fn drawn(&self) -> f32 {
        self.drawn.get()
    }
}

/// The rows in motion, by the key that follows a message through its
/// confirmation.
#[derive(Default)]
pub(crate) struct Rows(HashMap<RowKey, [Option<Run>; PARTS]>);

impl Rows {
    pub(crate) fn clear(&mut self) {
        self.0.clear();
    }

    pub(crate) fn len(&self) -> usize {
        self.0.len()
    }

    /// Starts `part` on the row `key`, unless motion holds still.
    pub(crate) fn start(&mut self, key: &RowKey, part: RowPart, cx: &App) {
        if crate::motion::still(cx) || (self.0.len() >= MAX_ROWS && !self.0.contains_key(key)) {
            return;
        }
        let runs = self.0.entry(key.clone()).or_default();
        runs[part as usize] = Some(Run::new(part.duration(), cx));
    }

    /// Drops the finished rows.
    pub(crate) fn prune(&mut self, cx: &App) {
        self.0
            .retain(|_, runs| runs.iter().flatten().any(|run| !run.done(cx)));
    }

    /// Whether `key` still animates; a finished row is forgotten, so the
    /// timeline draws it plainly and nothing replays it.
    pub(crate) fn running(&mut self, key: &RowKey, cx: &App) -> bool {
        let Some(runs) = self.0.get(key) else {
            return false;
        };
        let running = runs.iter().flatten().any(|r| !r.done(cx));
        if !running {
            self.0.remove(key);
        }
        running
    }

    pub(crate) fn run(&self, key: &RowKey, part: RowPart) -> Option<&Run> {
        self.0.get(key)?[part as usize].as_ref()
    }
}

/// `child` drawn `dy` below its place, without laying anything out again.
pub(crate) struct Offset {
    dy: Pixels,
    child: AnyElement,
}

impl Offset {
    pub(crate) fn new(dy: Pixels, child: impl IntoElement) -> Self {
        Self {
            dy,
            child: child.into_any_element(),
        }
    }
}

impl Element for Offset {
    type RequestLayoutState = ();
    type PrepaintState = ();

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static std::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, ()) {
        (self.child.request_layout(window, cx), ())
    }

    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        _: Bounds<Pixels>,
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        window.with_element_offset(point(px(0.0), self.dy), |window| {
            self.child.prepaint(window, cx);
        });
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        _: Bounds<Pixels>,
        _: &mut (),
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        self.child.paint(window, cx);
    }
}
