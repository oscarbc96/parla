//! The tree of panes: GPUI-free, so it is unit tested on its own.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

/// The most panes one window holds; changes only by a reviewed edit.
pub const MAX_PANES: usize = 4;

/// Rectangles closer than this count as equal: a divider and rounding.
const EPSILON: f32 = 1.5;
/// A stored ratio stays this far from 0 and 1.
const MIN_RATIO: f32 = 0.01;

/// Unique in the window, never reused.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct PaneId(u32);

impl PaneId {
    /// The number, for element ids.
    pub fn number(self) -> u32 {
        self.0
    }
}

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

    /// The two parts `ratio` divides this rectangle into along `axis`.
    fn cut(self, axis: Axis, ratio: f32) -> (Rect, Rect) {
        let (mut first, mut second) = (self, self);
        match axis {
            Axis::Row => {
                first.width = self.width * ratio;
                second.x += first.width;
                second.width -= first.width;
            }
            Axis::Column => {
                first.height = self.height * ratio;
                second.y += first.height;
                second.height -= first.height;
            }
        }
        (first, second)
    }

    /// The gap to `other` and the distance between centres on the other axis,
    /// when `other` lies in `dir` and overlaps this rectangle across it.
    fn facing(&self, other: &Rect, dir: Dir) -> Option<(f32, f32)> {
        let (right, bottom) = (self.x + self.width, self.y + self.height);
        let (other_right, other_bottom) = (other.x + other.width, other.y + other.height);
        let gap = match dir {
            Dir::Left => self.x - other_right,
            Dir::Right => other.x - right,
            Dir::Up => self.y - other_bottom,
            Dir::Down => other.y - bottom,
        };
        let (overlap, offset) = match dir {
            Dir::Left | Dir::Right => (
                bottom.min(other_bottom) - self.y.max(other.y),
                (self.y + bottom) - (other.y + other_bottom),
            ),
            Dir::Up | Dir::Down => (
                right.min(other_right) - self.x.max(other.x),
                (self.x + right) - (other.x + other_right),
            ),
        };
        (gap >= -EPSILON && overlap > EPSILON).then_some((gap, offset.abs() / 2.0))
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

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(try_from = "Saved")]
pub struct Tree {
    root: Node,
    focused: PaneId,
    zoomed: Option<PaneId>,
    next_id: u32,
    /// Panes in the order they were focused, the latest last; breaks ties in
    /// [`Tree::neighbour`] and is not saved.
    #[serde(skip)]
    recent: Vec<PaneId>,
}

impl PartialEq for Tree {
    fn eq(&self, other: &Self) -> bool {
        self.root == other.root
            && self.focused == other.focused
            && self.zoomed == other.zoomed
            && self.next_id == other.next_id
    }
}

/// [`Tree`] as written, before its invariants are checked.
#[derive(Deserialize)]
struct Saved {
    root: Node,
    focused: PaneId,
    zoomed: Option<PaneId>,
    next_id: u32,
}

impl TryFrom<Saved> for Tree {
    /// A code, not prose: it only reaches serde's error.
    type Error = &'static str;

    fn try_from(saved: Saved) -> Result<Self, Self::Error> {
        let mut panes = Vec::new();
        saved.root.leaves(&mut panes);
        if panes.len() > MAX_PANES {
            return Err("too-many-panes");
        }
        if (1..panes.len()).any(|i| panes[..i].contains(&panes[i])) {
            return Err("repeated-pane-id");
        }
        if !panes.contains(&saved.focused) || saved.zoomed.is_some_and(|id| !panes.contains(&id)) {
            return Err("unknown-focused-or-zoomed-pane");
        }
        if panes.iter().any(|id| id.0 >= saved.next_id) {
            return Err("next-pane-id-already-used");
        }
        if !saved.root.ratios_valid() {
            return Err("ratio-out-of-range");
        }
        Ok(Self {
            root: saved.root,
            focused: saved.focused,
            zoomed: saved.zoomed,
            next_id: saved.next_id,
            recent: vec![saved.focused],
        })
    }
}

impl Node {
    /// Appends the panes in reading order.
    fn leaves(&self, out: &mut Vec<PaneId>) {
        match self {
            Node::Leaf(id) => out.push(*id),
            Node::Split { first, second, .. } => {
                first.leaves(out);
                second.leaves(out);
            }
        }
    }

    fn ratios_valid(&self) -> bool {
        match self {
            Node::Leaf(_) => true,
            Node::Split {
                ratio,
                first,
                second,
                ..
            } => *ratio > 0.0 && *ratio < 1.0 && first.ratios_valid() && second.ratios_valid(),
        }
    }

    fn layout(&self, area: Rect, out: &mut Rects) {
        match self {
            Node::Leaf(id) => {
                out.insert(*id, area);
            }
            Node::Split {
                axis,
                ratio,
                first,
                second,
            } => {
                let (a, b) = area.cut(*axis, *ratio);
                first.layout(a, out);
                second.layout(b, out);
            }
        }
    }

    fn leaf_mut(&mut self, pane: PaneId) -> Option<&mut Node> {
        match self {
            Node::Leaf(id) if *id == pane => Some(self),
            Node::Leaf(_) => None,
            Node::Split { first, second, .. } => {
                first.leaf_mut(pane).or_else(|| second.leaf_mut(pane))
            }
        }
    }

    /// The split holding `pane` as a direct child, and whether it is the first.
    fn parent_mut(&mut self, pane: PaneId) -> Option<(&mut Node, bool)> {
        let is_pane = |node: &Node| matches!(node, Node::Leaf(id) if *id == pane);
        let side = match self {
            Node::Leaf(_) => return None,
            Node::Split { first, second, .. } => {
                if is_pane(first) {
                    Some(true)
                } else if is_pane(second) {
                    Some(false)
                } else {
                    None
                }
            }
        };
        if let Some(is_first) = side {
            return Some((self, is_first));
        }
        match self {
            Node::Leaf(_) => None,
            Node::Split { first, second, .. } => {
                first.parent_mut(pane).or_else(|| second.parent_mut(pane))
            }
        }
    }

    /// The `index`th split in pre-order, with the area it divides.
    fn split_at_mut(&mut self, index: &mut u32, area: Rect) -> Option<(&mut Node, Rect)> {
        if matches!(self, Node::Leaf(_)) {
            return None;
        }
        if *index == 0 {
            return Some((self, area));
        }
        *index -= 1;
        let Node::Split {
            axis,
            ratio,
            first,
            second,
        } = self
        else {
            return None;
        };
        let (a, b) = area.cut(*axis, *ratio);
        first
            .split_at_mut(index, a)
            .or_else(|| second.split_at_mut(index, b))
    }

    /// The length this subtree needs along `along` so that no pane in it is
    /// shorter than `min`.
    fn required(&self, along: Axis, min: f32) -> f32 {
        match self {
            Node::Leaf(_) => min,
            Node::Split {
                axis,
                ratio,
                first,
                second,
            } => {
                let a = first.required(along, min);
                let b = second.required(along, min);
                if *axis == along {
                    (a / ratio).max(b / (1.0 - ratio))
                } else {
                    a.max(b)
                }
            }
        }
    }

    fn equalize(&mut self) {
        if let Node::Split {
            ratio,
            first,
            second,
            ..
        } = self
        {
            *ratio = 0.5;
            first.equalize();
            second.equalize();
        }
    }
}

impl Default for Tree {
    fn default() -> Self {
        Self::new()
    }
}

impl Tree {
    /// One focused pane.
    pub fn new() -> Self {
        let first = PaneId(0);
        Self {
            root: Node::Leaf(first),
            focused: first,
            zoomed: None,
            next_id: 1,
            recent: vec![first],
        }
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

    /// Focuses `id`; false when there is no such pane.
    pub fn focus(&mut self, id: PaneId) -> bool {
        if !self.leaves().any(|pane| pane == id) {
            return false;
        }
        self.focused = id;
        self.recent.retain(|pane| *pane != id);
        self.recent.push(id);
        true
    }

    /// Splits the focused pane in half and focuses the new one, which is to
    /// the right (`Row`) or below (`Column`).
    pub fn split(&mut self, axis: Axis) -> Result<PaneId, Full> {
        if self.leaves().count() >= MAX_PANES {
            return Err(Full);
        }
        let new = PaneId(self.next_id);
        let next_id = self.next_id.checked_add(1).ok_or(Full)?;
        let old = self.focused;
        let leaf = self.root.leaf_mut(old).ok_or(Full)?;
        *leaf = Node::Split {
            axis,
            ratio: 0.5,
            first: Box::new(Node::Leaf(old)),
            second: Box::new(Node::Leaf(new)),
        };
        self.next_id = next_id;
        self.zoomed = None;
        self.focus(new);
        Ok(new)
    }

    /// Removes `id`: its sibling takes the space. When `id` had the focus it
    /// goes to the nearest pane in that sibling.
    pub fn close(&mut self, id: PaneId) -> Closed {
        // Any size works: only the proportions matter.
        let rects = self.layout(Rect {
            x: 0.0,
            y: 0.0,
            width: 10_000.0,
            height: 10_000.0,
        });
        if !rects.contains_key(&id) {
            return Closed::NotFound;
        }
        let Some((parent, is_first)) = self.root.parent_mut(id) else {
            return Closed::LastPane;
        };
        let Node::Split {
            axis,
            first,
            second,
            ..
        } = parent
        else {
            return Closed::NotFound;
        };
        let dir = match (*axis, is_first) {
            (Axis::Row, true) => Dir::Right,
            (Axis::Row, false) => Dir::Left,
            (Axis::Column, true) => Dir::Down,
            (Axis::Column, false) => Dir::Up,
        };
        let sibling = if is_first { second } else { first };
        let sibling = std::mem::replace(sibling.as_mut(), Node::Leaf(id));
        let mut near = Vec::new();
        sibling.leaves(&mut near);
        *parent = sibling;

        if self.focused == id {
            let candidates: Rects = rects
                .into_iter()
                .filter(|(pane, _)| *pane == id || near.contains(pane))
                .collect();
            let next = self.neighbour(id, dir, &candidates).unwrap_or(near[0]);
            self.focus(next);
        }
        self.recent.retain(|pane| *pane != id);
        if self.zoomed == Some(id) {
            self.zoomed = None;
        }
        Closed::Pane {
            focused: self.focused,
        }
    }

    /// Where each pane sits when the tree fills `area`.
    pub fn layout(&self, area: Rect) -> Rects {
        let mut rects = Rects::new();
        self.root.layout(area, &mut rects);
        rects
    }

    /// The pane facing `from` in `dir`: the closest edge, then the nearest
    /// centre along the other axis, then the one focused most recently.
    pub fn neighbour(&self, from: PaneId, dir: Dir, rects: &Rects) -> Option<PaneId> {
        let origin = rects.get(&from)?;
        let mut facing: Vec<(PaneId, f32, f32)> = rects
            .iter()
            .filter(|(id, _)| **id != from)
            .filter_map(|(id, rect)| {
                let (gap, offset) = origin.facing(rect, dir)?;
                Some((*id, gap, offset))
            })
            .collect();
        let gap = facing.iter().map(|f| f.1).min_by(f32::total_cmp)?;
        facing.retain(|f| f.1 <= gap + EPSILON);
        let offset = facing.iter().map(|f| f.2).min_by(f32::total_cmp)?;
        facing.retain(|f| f.2 <= offset + EPSILON);
        facing
            .into_iter()
            .map(|f| f.0)
            .max_by_key(|id| self.recent.iter().position(|pane| pane == id))
    }

    /// Moves `divider` towards `ratio`, stopping where a pane would get smaller
    /// than `min`; `area` is what the whole tree fills. Returns the ratio set,
    /// or `None` when nothing changed: no such divider, a ratio that is not a
    /// number, or no room for the minimums.
    pub fn resize(&mut self, divider: DividerId, ratio: f32, area: Size, min: Size) -> Option<f32> {
        if !ratio.is_finite() {
            return None;
        }
        let area = Rect {
            x: 0.0,
            y: 0.0,
            width: area.width,
            height: area.height,
        };
        let mut index = divider.0;
        let (node, area) = self.root.split_at_mut(&mut index, area)?;
        let Node::Split {
            axis,
            ratio: current,
            first,
            second,
        } = node
        else {
            return None;
        };
        let (length, min) = match axis {
            Axis::Row => (area.width, min.width),
            Axis::Column => (area.height, min.height),
        };
        let low = first.required(*axis, min) / length;
        let high = 1.0 - second.required(*axis, min) / length;
        if low.is_nan() || high.is_nan() || low > high + 1e-4 {
            return None;
        }
        *current = ratio
            .max(low)
            .min(high.max(low))
            .clamp(MIN_RATIO, 1.0 - MIN_RATIO);
        Some(*current)
    }

    /// Every divider back to the middle.
    pub fn equalize(&mut self) {
        self.root.equalize();
    }

    /// The panes in reading order: left to right, top to bottom.
    pub fn leaves(&self) -> impl Iterator<Item = PaneId> {
        let mut panes = Vec::with_capacity(MAX_PANES);
        self.root.leaves(&mut panes);
        panes.into_iter()
    }
}
