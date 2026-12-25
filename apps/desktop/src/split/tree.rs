//! The tree of panes: GPUI-free, so it is unit tested on its own.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

/// The most panes one window holds; changes only by a reviewed edit.
pub const MAX_PANES: usize = 4;

/// Unique in the window, never reused.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct PaneId(u32);

/// `Row`: panes side by side. `Column`: stacked.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Axis {
    Row,
    Column,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Node {
    Leaf(PaneId),
    Split {
        axis: Axis,
        /// The share of `first` along `axis`.
        ratio: f32,
        first: Box<Node>,
        second: Box<Node>,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Dir {
    Left,
    Right,
    Up,
    Down,
}

/// A split node, by its position among the splits in pre-order.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DividerId(pub u32);

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Size {
    pub width: f32,
    pub height: f32,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Rect {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
}

impl Rect {
    pub fn size(&self) -> Size {
        Size {
            width: self.width,
            height: self.height,
        }
    }
}

/// Where each pane is drawn.
pub type Rects = BTreeMap<PaneId, Rect>;

/// The tree already holds [`MAX_PANES`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Full;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Closed {
    /// The pane is gone and `focused` has the focus.
    Pane {
        focused: PaneId,
    },
    /// The last pane stays: closing it closes the window.
    LastPane,
    NotFound,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Tree {
    root: Node,
    focused: PaneId,
    zoomed: Option<PaneId>,
    next_id: u32,
}

impl Tree {
    pub fn new() -> Self {
        todo!()
    }
    pub fn root(&self) -> &Node {
        &self.root
    }
    pub fn focused(&self) -> PaneId {
        self.focused
    }
    pub fn zoomed(&self) -> Option<PaneId> {
        self.zoomed
    }
    pub fn focus(&mut self, _id: PaneId) -> bool {
        todo!()
    }
    pub fn split(&mut self, _axis: Axis) -> Result<PaneId, Full> {
        todo!()
    }
    pub fn close(&mut self, _id: PaneId) -> Closed {
        todo!()
    }
    pub fn layout(&self, _area: Rect) -> Rects {
        todo!()
    }
    pub fn neighbour(&self, _from: PaneId, _dir: Dir, _rects: &Rects) -> Option<PaneId> {
        todo!()
    }
    pub fn resize(
        &mut self,
        _divider: DividerId,
        _ratio: f32,
        _area: Size,
        _min: Size,
    ) -> Option<f32> {
        todo!()
    }
    pub fn equalize(&mut self) {
        todo!()
    }
    pub fn leaves(&self) -> impl Iterator<Item = PaneId> {
        std::iter::empty()
    }
}
