//! The tree of panes: GPUI-free, so it is unit tested on its own.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

/// The most panes one window holds; changes only by a reviewed edit.
pub const MAX_PANES: usize = 4;

/// Rectangles closer than this count as equal: a divider and rounding.
const EPSILON: f32 = 1.5;
/// A stored ratio stays this far from 0 and 1.
const MIN_RATIO: f32 = 0.01;
/// Ratios closer than this draw the same.
const SAME_RATIO: f32 = 1e-4;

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

/// One split as laid out: its line and how far it moves.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Divider {
    pub id: DividerId,
    pub axis: Axis,
    /// The share of the first half as drawn.
    pub ratio: f32,
    /// The least and most [`Tree::resize`] sets; both `ratio` when the
    /// minimums do not fit.
    pub range: (f32, f32),
    /// The length the split divides, along `axis`.
    pub length: f32,
}

/// The ratios of a split of `length` that leave `first` and `second` the space
/// they need; `None` when both do not fit.
fn limits(length: f32, first: f32, second: f32) -> Option<(f32, f32)> {
    let (low, high) = (first / length, 1.0 - second / length);
    (!low.is_nan() && !high.is_nan() && low <= high + 1e-4).then(|| (low, high.max(low)))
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
        Self::checked(saved)
    }
}

impl Tree {
    /// A saved tree, cut to [`MAX_PANES`] when a newer version saved more: the
    /// focused pane and the first others stay. `None` when it is not valid.
    pub(crate) fn restore(saved: serde_json::Value) -> Option<Self> {
        let mut tree = Self::checked(serde_json::from_value(saved).ok()?).ok()?;
        let focused = tree.focused;
        let extra: Vec<PaneId> = tree
            .leaves()
            .filter(|id| *id != focused)
            .skip(MAX_PANES - 1)
            .collect();
        for id in extra {
            tree.close(id);
        }
        Some(tree)
    }

    /// Every invariant but the cap.
    fn checked(saved: Saved) -> Result<Self, &'static str> {
        let mut panes = Vec::new();
        saved.root.leaves(&mut panes);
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
        // Only the focused one of several panes can be zoomed.
        let zoomed = saved
            .zoomed
            .filter(|id| *id == saved.focused && panes.len() > 1);
        Ok(Self {
            root: saved.root,
            focused: saved.focused,
            zoomed,
            next_id: saved.next_id,
            recent: vec![saved.focused],
        })
    }
}

/// The length of `area` along `axis`, and the minimum that applies to it.
fn along(axis: Axis, area: Size, min: Size) -> (f32, f32) {
    match axis {
        Axis::Row => (area.width, min.width),
        Axis::Column => (area.height, min.height),
    }
}

impl Node {
    /// Exchanges the leaves holding `a` and `b`.
    fn swap(&mut self, a: PaneId, b: PaneId) {
        match self {
            Node::Leaf(id) if *id == a => *id = b,
            Node::Leaf(id) if *id == b => *id = a,
            Node::Leaf(_) => {}
            Node::Split { first, second, .. } => {
                first.swap(a, b);
                second.swap(a, b);
            }
        }
    }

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

    fn ratio_mut(&mut self) -> Option<&mut f32> {
        match self {
            Node::Leaf(_) => None,
            Node::Split { ratio, .. } => Some(ratio),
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

    /// The least length along `along` this subtree fits in with no pane
    /// shorter than `min`, its own dividers moved as needed.
    fn floor(&self, along: Axis, min: f32) -> f32 {
        match self {
            Node::Leaf(_) => min,
            Node::Split {
                axis,
                first,
                second,
                ..
            } => {
                let (a, b) = (first.floor(along, min), second.floor(along, min));
                if *axis == along { a + b } else { a.max(b) }
            }
        }
    }

    /// The ratio a split of `area` is drawn with: the stored one, moved as far
    /// as the minimums ask. Stored ratios stay, so a window that grows back
    /// gets its proportions back.
    fn drawn_ratio(&self, area: Rect, min: Size) -> Option<(Axis, f32)> {
        let Node::Split {
            axis,
            ratio,
            first,
            second,
        } = self
        else {
            return None;
        };
        let (length, min) = along(*axis, area.size(), min);
        let drawn = match limits(length, first.floor(*axis, min), second.floor(*axis, min)) {
            Some((low, high)) => ratio.clamp(low, high),
            None => *ratio,
        };
        Some((*axis, drawn))
    }

    /// The ratios a split of `area` can be moved to, its nested splits as
    /// drawn in it; `None` when the minimums do not fit.
    fn range(&self, area: Rect, min: Size) -> Option<(f32, f32)> {
        let (axis, ratio) = self.drawn_ratio(area, min)?;
        let Node::Split { first, second, .. } = self else {
            return None;
        };
        let (length, min) = along(axis, area.size(), min);
        limits(
            length,
            first.need(axis, min, length * ratio),
            second.need(axis, min, length * (1.0 - ratio)),
        )
    }

    /// What this subtree, drawn `length` long, asks of the divider beside it:
    /// its stored proportions while they fit, else the floor it is already
    /// being squeezed towards.
    fn need(&self, along: Axis, min: f32, length: f32) -> f32 {
        let kept = self.required(along, min);
        if kept <= length + 0.5 {
            kept.min(length)
        } else {
            self.floor(along, min)
        }
    }

    fn layout(&self, area: Rect, min: Size, out: &mut Rects, dividers: &mut Vec<Divider>) {
        match self {
            Node::Leaf(id) => {
                out.insert(*id, area);
            }
            Node::Split { first, second, .. } => {
                let Some((axis, ratio)) = self.drawn_ratio(area, min) else {
                    return;
                };
                let (length, _) = along(axis, area.size(), min);
                let range = self.range(area, min);
                dividers.push(Divider {
                    id: DividerId(dividers.len() as u32),
                    axis,
                    ratio,
                    range: range.unwrap_or((ratio, ratio)),
                    length,
                });
                let (a, b) = area.cut(axis, ratio);
                first.layout(a, min, out, dividers);
                second.layout(b, min, out, dividers);
            }
        }
    }

    /// The innermost split along `axis` above `pane`, `above` being the one
    /// found so far; `None` when `pane` is not here. `index` counts the splits
    /// in pre-order.
    fn divider_above(
        &self,
        pane: PaneId,
        axis: Axis,
        index: &mut u32,
        above: Option<DividerId>,
    ) -> Option<Option<DividerId>> {
        match self {
            Node::Leaf(id) => (*id == pane).then_some(above),
            Node::Split {
                axis: own,
                first,
                second,
                ..
            } => {
                let here = DividerId(*index);
                *index += 1;
                let above = if *own == axis { Some(here) } else { above };
                first
                    .divider_above(pane, axis, index, above)
                    .or_else(|| second.divider_above(pane, axis, index, above))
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
    fn split_at_mut(
        &mut self,
        index: &mut u32,
        area: Rect,
        min: Size,
    ) -> Option<(&mut Node, Rect)> {
        let (axis, ratio) = self.drawn_ratio(area, min)?;
        if *index == 0 {
            return Some((self, area));
        }
        *index -= 1;
        let Node::Split { first, second, .. } = self else {
            return None;
        };
        let (a, b) = area.cut(axis, ratio);
        first
            .split_at_mut(index, a, min)
            .or_else(|| second.split_at_mut(index, b, min))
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
        // A hidden pane never holds the focus.
        if self.zoomed != Some(id) {
            self.zoomed = None;
        }
        self.recent.retain(|pane| *pane != id);
        self.recent.push(id);
        true
    }

    /// Zooms the focused pane, or ends the zoom. False with a single pane,
    /// which has nothing to hide.
    pub fn toggle_zoom(&mut self) -> bool {
        if self.leaves().count() < 2 {
            return false;
        }
        self.zoomed = match self.zoomed {
            Some(_) => None,
            None => Some(self.focused),
        };
        true
    }

    /// Exchanges the places of panes `a` and `b`; the splits keep their
    /// ratios. False unless both are panes and they differ.
    pub fn swap(&mut self, a: PaneId, b: PaneId) -> bool {
        let has = |id| self.leaves().any(|pane| pane == id);
        if a == b || !has(a) || !has(b) {
            return false;
        }
        self.root.swap(a, b);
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
        if self.zoomed == Some(id) || self.leaves().count() < 2 {
            self.zoomed = None;
        }
        Closed::Pane {
            focused: self.focused,
        }
    }

    /// Where each pane sits when the tree fills `area`.
    pub fn layout(&self, area: Rect) -> Rects {
        self.arrange(
            area,
            Size {
                width: 0.0,
                height: 0.0,
            },
        )
        .0
    }

    /// [`Tree::layout`] with no pane under `min` where they fit, and the
    /// dividers in [`DividerId`] order.
    pub fn arrange(&self, area: Rect, min: Size) -> (Rects, Vec<Divider>) {
        let mut rects = Rects::new();
        let mut dividers = Vec::with_capacity(MAX_PANES);
        self.root.layout(area, min, &mut rects, &mut dividers);
        (rects, dividers)
    }

    /// The divider along `axis` closest to `pane`.
    pub fn nearest_divider(&self, pane: PaneId, axis: Axis) -> Option<DividerId> {
        self.root.divider_above(pane, axis, &mut 0, None)?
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
        let (node, area) = self.split_of(divider, area, min)?;
        let (_, drawn) = node.drawn_ratio(area, min)?;
        let (low, high) = node.range(area, min)?;
        let to = ratio.clamp(low, high).clamp(MIN_RATIO, 1.0 - MIN_RATIO);
        // A push into the limit a smaller window draws the divider at moves
        // nothing, so the stored proportion stays.
        if (to - drawn).abs() < SAME_RATIO {
            return None;
        }
        *node.ratio_mut()? = to;
        Some(to)
    }

    /// Puts `divider` back in the middle, or as near it as the panes allow.
    /// The middle itself is stored where it draws the same, so a window that
    /// grows shows it. Returns the ratio stored, or `None` when nothing
    /// changed, as [`Tree::resize`].
    pub fn reset(&mut self, divider: DividerId, area: Size, min: Size) -> Option<f32> {
        let (node, area) = self.split_of(divider, area, min)?;
        let (_, drawn) = node.drawn_ratio(area, min)?;
        let (low, high) = node.range(area, min)?;
        let near = 0.5_f32.clamp(low, high);
        let stored = *node.ratio_mut()?;
        *node.ratio_mut()? = 0.5;
        let (_, middle) = node.drawn_ratio(area, min)?;
        let to = if (middle - near).abs() < SAME_RATIO {
            0.5
        } else if (near - drawn).abs() < SAME_RATIO {
            stored
        } else {
            near
        };
        *node.ratio_mut()? = to;
        (to != stored).then_some(to)
    }

    /// The split behind `divider` and the area it divides when the tree fills
    /// `area`.
    fn split_of(&mut self, divider: DividerId, area: Size, min: Size) -> Option<(&mut Node, Rect)> {
        let area = Rect {
            x: 0.0,
            y: 0.0,
            width: area.width,
            height: area.height,
        };
        let mut index = divider.0;
        self.root.split_at_mut(&mut index, area, min)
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
