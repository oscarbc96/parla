//! Split view: panes in one window (`docs/design/split-panes.md`).

mod tree;

pub use tree::{
    Axis, Closed, Dir, DividerId, Full, MAX_PANES, Node, PaneId, Rect, Rects, Size, Tree,
};
