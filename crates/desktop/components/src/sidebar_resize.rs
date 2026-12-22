//! The sidebar's width as the user sets it: dragged, stepped, reset, or
//! collapsed. A pure model, no GPUI entities; the view feeds it pointer
//! positions and reads back what to show.

use gpui::{Pixels, px};
use themes::metrics::{
    LAYOUT_CENTER_MIN, LAYOUT_DETAIL_PANEL, LAYOUT_DETAIL_PANEL_MAX, LAYOUT_DETAIL_PANEL_MIN,
    LAYOUT_SIDEBAR, LAYOUT_SIDEBAR_COLLAPSE, LAYOUT_SIDEBAR_MAX, LAYOUT_SIDEBAR_MIN,
    LAYOUT_TIMELINE_MIN, SPACE_6,
};

/// Width change of one keyboard step.
pub const STEP: Pixels = SPACE_6;

/// What a drag in progress would do if released now.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum DragPreview {
    /// The sidebar takes this width.
    Width(Pixels),
    /// Released here the sidebar closes.
    Collapsing,
}

/// The width the user chose and whether the sidebar is closed. Closing keeps
/// the chosen width so reopening restores it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SidebarWidth {
    chosen: Pixels,
    collapsed: bool,
}

impl Default for SidebarWidth {
    fn default() -> Self {
        Self {
            chosen: LAYOUT_SIDEBAR,
            collapsed: false,
        }
    }
}

fn clamp(w: Pixels) -> Pixels {
    w.max(LAYOUT_SIDEBAR_MIN).min(LAYOUT_SIDEBAR_MAX)
}

impl SidebarWidth {
    /// From a saved width (any value: clamped, non-finite gives the default).
    pub fn restore(width: f32, collapsed: bool) -> Self {
        let chosen = if width.is_finite() {
            clamp(px(width))
        } else {
            LAYOUT_SIDEBAR
        };
        Self { chosen, collapsed }
    }

    pub fn chosen(&self) -> Pixels {
        self.chosen
    }

    pub fn collapsed(&self) -> bool {
        self.collapsed
    }

    /// The width to lay out in a window `viewport` wide: 0 when closed, else
    /// the chosen width, reduced so the conversation keeps its minimum, but
    /// never under the sidebar minimum. `reserved` is the width outside the
    /// sidebar and the conversation: the rail (when drawn) and a fixed-width
    /// panel on the right (when open).
    pub fn shown(&self, viewport: Pixels, reserved: Pixels) -> Pixels {
        if self.collapsed {
            return px(0.0);
        }
        let room = (viewport - reserved - LAYOUT_CENTER_MIN).max(LAYOUT_SIDEBAR_MIN);
        clamp(self.chosen).min(room)
    }

    /// The width on screen becomes the chosen one, so a step starts from what
    /// the user sees when the window limits it. Nothing changes while closed.
    pub fn commit_shown(&mut self, shown: Pixels) {
        if !self.collapsed {
            self.chosen = clamp(shown);
        }
    }

    /// The pointer is `x` from the sidebar's left edge.
    pub fn drag_to(&self, x: Pixels) -> DragPreview {
        if x < LAYOUT_SIDEBAR_COLLAPSE {
            DragPreview::Collapsing
        } else {
            DragPreview::Width(clamp(x))
        }
    }

    pub fn end_drag(&mut self, preview: DragPreview) {
        match preview {
            DragPreview::Width(w) => {
                self.chosen = clamp(w);
                self.collapsed = false;
            }
            DragPreview::Collapsing => self.collapsed = true,
        }
    }

    /// Back to the default width (double click).
    pub fn reset(&mut self) {
        self.chosen = LAYOUT_SIDEBAR;
    }

    /// Widens (positive) or narrows by `delta_steps` times [`STEP`].
    pub fn step(&mut self, delta_steps: i32) {
        self.chosen = clamp(self.chosen + STEP * delta_steps as f32);
    }

    pub fn collapse(&mut self) {
        self.collapsed = true;
    }

    pub fn reopen(&mut self) {
        self.collapsed = false;
    }

    pub fn toggle(&mut self) {
        self.collapsed = !self.collapsed;
    }
}

/// The width the user chose for the side panel on the right.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PanelWidth {
    chosen: Pixels,
}

impl Default for PanelWidth {
    fn default() -> Self {
        Self {
            chosen: LAYOUT_DETAIL_PANEL,
        }
    }
}

fn clamp_panel(w: Pixels) -> Pixels {
    w.max(LAYOUT_DETAIL_PANEL_MIN).min(LAYOUT_DETAIL_PANEL_MAX)
}

impl PanelWidth {
    /// From a saved width (any value: clamped, non-finite gives the default).
    pub fn restore(width: f32) -> Self {
        if width.is_finite() {
            Self {
                chosen: clamp_panel(px(width)),
            }
        } else {
            Self::default()
        }
    }

    pub fn chosen(&self) -> Pixels {
        self.chosen
    }

    /// The width to lay out in a window `viewport` wide where `taken` is the
    /// rail and sidebar: the chosen one, reduced so the conversation keeps
    /// its minimum, but never under the panel minimum.
    pub fn shown(&self, viewport: Pixels, taken: Pixels) -> Pixels {
        let room = (viewport - taken - LAYOUT_TIMELINE_MIN).max(LAYOUT_DETAIL_PANEL_MIN);
        self.chosen.min(room)
    }

    pub fn set(&mut self, width: Pixels) {
        self.chosen = clamp_panel(width);
    }

    /// Back to the default width (double click).
    pub fn reset(&mut self) {
        self.chosen = LAYOUT_DETAIL_PANEL;
    }

    /// Widens (positive) or narrows by `delta_steps` times [`STEP`].
    pub fn step(&mut self, delta_steps: i32) {
        self.set(self.chosen + STEP * delta_steps as f32);
    }
}
