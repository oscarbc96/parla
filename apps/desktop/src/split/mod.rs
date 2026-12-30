//! Split view: panes in one window (`docs/design/split-panes.md`).

pub(crate) mod pane;
mod tree;

pub use tree::{
    Axis, Closed, Dir, Divider, DividerId, Full, MAX_PANES, Node, PaneId, Rect, Rects, Size, Tree,
};
