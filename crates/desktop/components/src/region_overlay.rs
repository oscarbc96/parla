//! Choosing a region of a display to share (PAR-053): a dimmed overlay the
//! host opens over one display. The person drags a rectangle, moves it, pulls
//! its handles or nudges it with the arrow keys, and confirms with Enter or
//! Share, or cancels with Escape.
//!
//! [`RegionSelection`] is the pure model (points, display-local, no GPUI);
//! [`RegionOverlay`] draws it and emits [`RegionOverlayEvent`]. The window
//! covers exactly one display, so window coordinates are display-local
//! points. Nothing runs while the overlay is idle: it repaints only when the
//! selection changes.

use gpui::{
    App, Context, EventEmitter, FocusHandle, InteractiveElement as _, IntoElement, KeyDownEvent,
    MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, ParentElement as _, Render,
    Styled as _, Window, div, prelude::*, px,
};
use themes::{ActiveTheme as _, metrics, parla_tokens};

use crate::controls::{ButtonKind, button, on_activate_app};
use crate::share_picker::ShareRect;

/// The smallest side of a region, in points (the capture layer's
/// `MIN_REGION_POINTS`).
pub const MIN_REGION_POINTS: u32 = 32;

/// How far from a handle's centre, per axis, a press grabs it on `r`: the
/// slop, at most a quarter of a side so the handles never reach the middle.
/// The view draws exactly this hit area.
fn handle_grab(r: ShareRect) -> (f32, f32) {
    (
        handle_slop().min(r.width as f32 / 4.0),
        handle_slop().min(r.height as f32 / 4.0),
    )
}

/// How far from a handle's centre a press still grabs it, in points
/// (`SPACE_6`); a small rect gives its handles less, so its centre stays a
/// grip for moving it.
fn handle_slop() -> f32 {
    metrics::SPACE_6.as_f32()
}

/// The pointer shape the picker wants at a point (no GPUI types: the view maps
/// it to a `CursorStyle`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RegionCursor {
    /// Drawing a new rectangle.
    Crosshair,
    /// Over the rectangle: it can be dragged.
    Move,
    /// Dragging the rectangle.
    Moving,
    /// A north or south handle.
    ResizeUpDown,
    /// An east or west handle.
    ResizeLeftRight,
    /// The north-west or south-east handle.
    ResizeUpLeftDownRight,
    /// The north-east or south-west handle.
    ResizeUpRightDownLeft,
}

/// One of the eight handles on the selection's edges and corners.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Handle {
    NorthWest,
    North,
    NorthEast,
    East,
    SouthEast,
    South,
    SouthWest,
    West,
}

impl Handle {
    const ALL: [Handle; 8] = [
        Handle::NorthWest,
        Handle::NorthEast,
        Handle::SouthEast,
        Handle::SouthWest,
        Handle::North,
        Handle::East,
        Handle::South,
        Handle::West,
    ];

    /// The resize cursor for this handle.
    pub fn cursor(self) -> RegionCursor {
        match self {
            Handle::North | Handle::South => RegionCursor::ResizeUpDown,
            Handle::East | Handle::West => RegionCursor::ResizeLeftRight,
            Handle::NorthWest | Handle::SouthEast => RegionCursor::ResizeUpLeftDownRight,
            Handle::NorthEast | Handle::SouthWest => RegionCursor::ResizeUpRightDownLeft,
        }
    }

    fn moves_left(self) -> bool {
        matches!(self, Handle::NorthWest | Handle::West | Handle::SouthWest)
    }
    fn moves_right(self) -> bool {
        matches!(self, Handle::NorthEast | Handle::East | Handle::SouthEast)
    }
    fn moves_top(self) -> bool {
        matches!(self, Handle::NorthWest | Handle::North | Handle::NorthEast)
    }
    fn moves_bottom(self) -> bool {
        matches!(self, Handle::SouthWest | Handle::South | Handle::SouthEast)
    }

    /// The handle's centre on `r`, in points.
    fn at(self, r: ShareRect) -> (f32, f32) {
        let (x, y, w, h) = (r.x as f32, r.y as f32, r.width as f32, r.height as f32);
        let cx = if self.moves_left() {
            x
        } else if self.moves_right() {
            x + w
        } else {
            x + w / 2.0
        };
        let cy = if self.moves_top() {
            y
        } else if self.moves_bottom() {
            y + h
        } else {
            y + h / 2.0
        };
        (cx, cy)
    }
}

/// An arrow key's direction.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ArrowDir {
    Left,
    Right,
    Up,
    Down,
}

/// What the person did, in display points.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum RegionInput {
    Down(f32, f32),
    Move(f32, f32),
    Up,
    /// An arrow key: moves the rect by one point; with Shift resizes its
    /// right or bottom edge by one point.
    Arrow {
        dir: ArrowDir,
        shift: bool,
    },
    Confirm,
    Cancel,
}

/// What an input did to the selection.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RegionOutcome {
    None,
    /// The rect changed: repaint.
    Changed,
    Confirm(ShareRect),
    Cancel,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Drag {
    Idle,
    /// A new rect from the point where the press started.
    New {
        anchor: (f32, f32),
    },
    /// Moving the rect; `grab` is where the press landed.
    Move {
        grab: (f32, f32),
        origin: ShareRect,
    },
    Resize {
        handle: Handle,
        grab: (f32, f32),
        origin: ShareRect,
    },
}

/// The selection on one display, in points: the rect (if any) and the drag in
/// progress.
#[derive(Clone, Debug, PartialEq)]
pub struct RegionSelection {
    display: (u32, u32),
    rect: Option<ShareRect>,
    drag: Drag,
}

impl RegionSelection {
    /// A selection on a display of `display_w` x `display_h` points, with
    /// `initial` (clamped to the display) when changing a region.
    pub fn new(display_w: u32, display_h: u32, initial: Option<ShareRect>) -> Self {
        let mut s = Self {
            display: (display_w, display_h),
            rect: None,
            drag: Drag::Idle,
        };
        s.rect = initial.map(|r| s.clamp_rect(r));
        s
    }

    /// The selected rect, if any.
    pub fn rect(&self) -> Option<ShareRect> {
        self.rect
    }

    /// The display's size in points.
    pub fn display(&self) -> (u32, u32) {
        self.display
    }

    /// Whether a drag (new, move or resize) is on.
    pub fn dragging(&self) -> bool {
        self.drag != Drag::Idle
    }

    /// The handle under a point, if the rect has one there.
    pub fn handle_at(&self, x: f32, y: f32) -> Option<Handle> {
        let r = self.rect?;
        let (slop_x, slop_y) = handle_grab(r);
        Handle::ALL.into_iter().find(|h| {
            let (hx, hy) = h.at(r);
            (x - hx).abs() <= slop_x && (y - hy).abs() <= slop_y
        })
    }

    /// The pointer shape at a point: the drag's own while one is on, else
    /// the handle's, the move hand inside the rect, the crosshair elsewhere.
    pub fn cursor_at(&self, x: f32, y: f32) -> RegionCursor {
        match self.drag {
            Drag::New { .. } => return RegionCursor::Crosshair,
            Drag::Move { .. } => return RegionCursor::Moving,
            Drag::Resize { handle, .. } => return handle.cursor(),
            Drag::Idle => {}
        }
        if let Some(h) = self.handle_at(x, y) {
            return h.cursor();
        }
        match self.rect {
            Some(r)
                if x >= r.x as f32
                    && x <= (r.x + r.width) as f32
                    && y >= r.y as f32
                    && y <= (r.y + r.height) as f32 =>
            {
                RegionCursor::Move
            }
            _ => RegionCursor::Crosshair,
        }
    }

    fn min_side(&self, max: u32) -> u32 {
        MIN_REGION_POINTS.min(max)
    }

    /// `r` with its size at least the minimum and its edges on the display.
    fn clamp_rect(&self, r: ShareRect) -> ShareRect {
        let (dw, dh) = self.display;
        let width = r.width.clamp(self.min_side(dw), dw);
        let height = r.height.clamp(self.min_side(dh), dh);
        ShareRect {
            x: r.x.min(dw - width),
            y: r.y.min(dh - height),
            width,
            height,
        }
    }

    fn clampf(v: f32, max: u32) -> i64 {
        (v.round() as i64).clamp(0, max as i64)
    }

    /// The span between two points on one axis: at least the minimum, inside
    /// `0..max`, growing away from `a` toward `b`.
    fn span(&self, a: f32, b: f32, max: u32) -> (u32, u32) {
        let min = self.min_side(max) as i64;
        let (a, b) = (Self::clampf(a, max), Self::clampf(b, max));
        let (mut lo, mut hi) = (a.min(b), a.max(b));
        if hi - lo < min {
            if b >= a {
                hi = lo + min;
                if hi > max as i64 {
                    hi = max as i64;
                    lo = hi - min;
                }
            } else {
                lo = hi - min;
                if lo < 0 {
                    lo = 0;
                    hi = min;
                }
            }
        }
        (lo as u32, (hi - lo) as u32)
    }

    fn set(&mut self, r: ShareRect) -> RegionOutcome {
        if self.rect == Some(r) {
            RegionOutcome::None
        } else {
            self.rect = Some(r);
            RegionOutcome::Changed
        }
    }

    /// Applies one input.
    pub fn apply(&mut self, input: RegionInput) -> RegionOutcome {
        let (dw, dh) = self.display;
        match input {
            RegionInput::Cancel => {
                self.drag = Drag::Idle;
                RegionOutcome::Cancel
            }
            RegionInput::Confirm => match self.rect {
                Some(r) => RegionOutcome::Confirm(r),
                None => RegionOutcome::None,
            },
            RegionInput::Down(x, y) => {
                self.drag = match self.rect {
                    Some(r) => match self.handle_at(x, y) {
                        Some(handle) => Drag::Resize {
                            handle,
                            grab: (x, y),
                            origin: r,
                        },
                        None if x >= r.x as f32
                            && x <= (r.x + r.width) as f32
                            && y >= r.y as f32
                            && y <= (r.y + r.height) as f32 =>
                        {
                            Drag::Move {
                                grab: (x, y),
                                origin: r,
                            }
                        }
                        None => Drag::New { anchor: (x, y) },
                    },
                    None => Drag::New { anchor: (x, y) },
                };
                RegionOutcome::None
            }
            RegionInput::Move(x, y) => match self.drag {
                Drag::Idle => RegionOutcome::None,
                Drag::New { anchor } => {
                    let (rx, width) = self.span(anchor.0, x, dw);
                    let (ry, height) = self.span(anchor.1, y, dh);
                    self.set(ShareRect {
                        x: rx,
                        y: ry,
                        width,
                        height,
                    })
                }
                Drag::Move { grab, origin } => {
                    let nx = (origin.x as i64 + (x - grab.0).round() as i64)
                        .clamp(0, (dw - origin.width) as i64);
                    let ny = (origin.y as i64 + (y - grab.1).round() as i64)
                        .clamp(0, (dh - origin.height) as i64);
                    self.set(ShareRect {
                        x: nx as u32,
                        y: ny as u32,
                        ..origin
                    })
                }
                Drag::Resize {
                    handle,
                    grab,
                    origin,
                } => {
                    let min = |max: u32| self.min_side(max) as i64;
                    let (dx, dy) = ((x - grab.0).round() as i64, (y - grab.1).round() as i64);
                    let (mut l, mut t) = (origin.x as i64, origin.y as i64);
                    let (mut r, mut b) = (l + origin.width as i64, t + origin.height as i64);
                    if handle.moves_left() {
                        l = (l + dx).clamp(0, r - min(dw));
                    }
                    if handle.moves_right() {
                        r = (r + dx).clamp(l + min(dw), dw as i64);
                    }
                    if handle.moves_top() {
                        t = (t + dy).clamp(0, b - min(dh));
                    }
                    if handle.moves_bottom() {
                        b = (b + dy).clamp(t + min(dh), dh as i64);
                    }
                    self.set(ShareRect {
                        x: l as u32,
                        y: t as u32,
                        width: (r - l) as u32,
                        height: (b - t) as u32,
                    })
                }
            },
            // Ending a drag brings the toolbar back, so it has to redraw: a
            // release does not repaint by itself.
            RegionInput::Up => {
                if std::mem::replace(&mut self.drag, Drag::Idle) == Drag::Idle {
                    RegionOutcome::None
                } else {
                    RegionOutcome::Changed
                }
            }
            RegionInput::Arrow { dir, shift } => {
                let Some(r) = self.rect else {
                    // Nothing yet: start with a centred rect of half the display.
                    let (w, h) = (dw / 2, dh / 2);
                    return self.set(self.clamp_rect(ShareRect {
                        x: (dw - w) / 2,
                        y: (dh - h) / 2,
                        width: w,
                        height: h,
                    }));
                };
                let step: i64 = match dir {
                    ArrowDir::Left | ArrowDir::Up => -1,
                    ArrowDir::Right | ArrowDir::Down => 1,
                };
                let horizontal = matches!(dir, ArrowDir::Left | ArrowDir::Right);
                let mut n = r;
                if shift {
                    if horizontal {
                        n.width = (r.width as i64 + step)
                            .clamp(self.min_side(dw) as i64, (dw - r.x) as i64)
                            as u32;
                    } else {
                        n.height = (r.height as i64 + step)
                            .clamp(self.min_side(dh) as i64, (dh - r.y) as i64)
                            as u32;
                    }
                } else if horizontal {
                    n.x = (r.x as i64 + step).clamp(0, (dw - r.width) as i64) as u32;
                } else {
                    n.y = (r.y as i64 + step).clamp(0, (dh - r.height) as i64) as u32;
                }
                self.set(n)
            }
        }
    }
}

/// What the overlay tells its host.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RegionOverlayEvent {
    Confirm(ShareRect),
    Cancel,
}

/// The selection overlay: fills its window (one display). The host opens the
/// window, calls [`RegionOverlay::focus`] once and closes it on an event.
pub struct RegionOverlay {
    selection: RegionSelection,
    focus: FocusHandle,
}

impl EventEmitter<RegionOverlayEvent> for RegionOverlay {}

impl RegionOverlay {
    /// An overlay on a display of the given size in points, with the region
    /// being changed, if any.
    pub fn new(display: (u32, u32), initial: Option<ShareRect>, cx: &mut Context<Self>) -> Self {
        Self {
            selection: RegionSelection::new(display.0, display.1, initial),
            focus: cx.focus_handle(),
        }
    }

    /// The selected rect, if any.
    pub fn rect(&self) -> Option<ShareRect> {
        self.selection.rect()
    }

    /// Takes the keyboard focus.
    pub fn focus(&self, window: &mut Window, cx: &mut App) {
        self.focus.focus(window, cx);
    }

    fn input(&mut self, input: RegionInput, cx: &mut Context<Self>) {
        match self.selection.apply(input) {
            RegionOutcome::None => {}
            RegionOutcome::Changed => cx.notify(),
            RegionOutcome::Confirm(r) => cx.emit(RegionOverlayEvent::Confirm(r)),
            RegionOutcome::Cancel => cx.emit(RegionOverlayEvent::Cancel),
        }
    }

    fn key(&mut self, e: &KeyDownEvent, cx: &mut Context<Self>) {
        let shift = e.keystroke.modifiers.shift;
        let input = match e.keystroke.key.as_str() {
            "left" => RegionInput::Arrow {
                dir: ArrowDir::Left,
                shift,
            },
            "right" => RegionInput::Arrow {
                dir: ArrowDir::Right,
                shift,
            },
            "up" => RegionInput::Arrow {
                dir: ArrowDir::Up,
                shift,
            },
            "down" => RegionInput::Arrow {
                dir: ArrowDir::Down,
                shift,
            },
            "enter" => RegionInput::Confirm,
            "escape" => RegionInput::Cancel,
            _ => return,
        };
        self.input(input, cx);
        cx.stop_propagation();
    }
}

fn gpui_cursor(c: RegionCursor) -> gpui::CursorStyle {
    use gpui::CursorStyle as C;
    match c {
        RegionCursor::Crosshair => C::Crosshair,
        RegionCursor::Move => C::OpenHand,
        RegionCursor::Moving => C::ClosedHand,
        RegionCursor::ResizeUpDown => C::ResizeUpDown,
        RegionCursor::ResizeLeftRight => C::ResizeLeftRight,
        RegionCursor::ResizeUpLeftDownRight => C::ResizeUpLeftDownRight,
        RegionCursor::ResizeUpRightDownLeft => C::ResizeUpRightDownLeft,
    }
}

fn pt(v: u32) -> gpui::Pixels {
    ptf(v as f32)
}

fn ptf(v: f32) -> gpui::Pixels {
    px(v) // design: allow a computed selection coordinate in points
}

impl Render for RegionOverlay {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let tokens = parla_tokens(theme);
        let colors = *theme.colors();
        let l = i18n::Translate::localizer(&**cx);
        let (dw, dh) = self.selection.display();
        let title = t!(l, "region-title").into_owned();
        let hint = t!(l, "region-hint").into_owned();

        let dim = |id: &'static str| div().id(id).absolute().bg(tokens.bg_overlay);
        let mut root = div()
            .id("region-overlay")
            .debug_selector(|| "region-overlay".to_string())
            .track_focus(&self.focus)
            .role(gpui::Role::Dialog)
            .aria_label(title)
            .aria_description(hint.clone())
            .relative()
            .size_full()
            .overflow_hidden()
            .cursor_crosshair()
            .text_color(colors.text)
            .font_family(crate::live_settings::ui_font(cx).0)
            .on_key_down(cx.listener(|this, e: &KeyDownEvent, _, cx| this.key(e, cx)))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, e: &MouseDownEvent, window, cx| {
                    this.focus(window, cx);
                    this.input(
                        RegionInput::Down(f32::from(e.position.x), f32::from(e.position.y)),
                        cx,
                    );
                }),
            )
            .on_mouse_move(cx.listener(|this, e: &MouseMoveEvent, _, cx| {
                this.input(
                    RegionInput::Move(f32::from(e.position.x), f32::from(e.position.y)),
                    cx,
                );
            }))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, _: &MouseUpEvent, _, cx| this.input(RegionInput::Up, cx)),
            )
            .on_mouse_up_out(
                MouseButton::Left,
                cx.listener(|this, _: &MouseUpEvent, _, cx| this.input(RegionInput::Up, cx)),
            );

        let Some(r) = self.selection.rect() else {
            return root.child(dim("region-dim").inset_0()).child(
                div()
                    .absolute()
                    .inset_0()
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(
                        div()
                            .id("region-hint")
                            .debug_selector(|| "region-hint".to_string())
                            .px(metrics::SPACE_6)
                            .py(metrics::SPACE_4)
                            .rounded(metrics::radius_md())
                            .border(metrics::border_width_hairline())
                            .border_color(colors.border)
                            .bg(colors.elevated_surface_background)
                            .text_size(metrics::font_size_md())
                            .child(hint),
                    ),
            );
        };

        let (right, bottom) = (r.x + r.width, r.y + r.height);
        // The dim around the hole: above, below, left and right of it.
        root = root
            .child(dim("region-dim-top").top_0().left_0().right_0().h(pt(r.y)))
            .child(
                dim("region-dim-bottom")
                    .top(pt(bottom))
                    .left_0()
                    .right_0()
                    .bottom_0(),
            )
            .child(
                dim("region-dim-left")
                    .top(pt(r.y))
                    .left_0()
                    .w(pt(r.x))
                    .h(pt(r.height)),
            )
            .child(
                dim("region-dim-right")
                    .top(pt(r.y))
                    .left(pt(right))
                    .right_0()
                    .h(pt(r.height)),
            );

        // The hole's corners follow the frame's: in each, a thick rounded
        // border clipped to the corner square dims what is outside the arc.
        // One radius for the frame, the masks and the dots: a small region
        // rounds no further than half of its shorter side.
        let corner_radius =
            crate::chip::fitted_radius(metrics::radius_lg(), pt(r.width), pt(r.height));
        let radius = corner_radius.as_f32();
        for (low_x, low_y) in [(true, true), (false, true), (true, false), (false, false)] {
            let x = if low_x {
                r.x as f32
            } else {
                right as f32 - radius
            };
            let y = if low_y {
                r.y as f32
            } else {
                bottom as f32 - radius
            };
            let out = |low: bool| ptf(if low { -radius } else { -2.0 * radius });
            root = root.child(
                div()
                    .absolute()
                    .left(ptf(x))
                    .top(ptf(y))
                    .size(corner_radius)
                    .overflow_hidden()
                    .child(
                        div()
                            .absolute()
                            .left(out(low_x))
                            .top(out(low_y))
                            .size(ptf(radius * 4.0))
                            .rounded(ptf(radius * 2.0))
                            .border(corner_radius)
                            .border_color(tokens.bg_overlay),
                    ),
            );
        }

        let size = t!(l, "region-size", width = r.width, height = r.height).into_owned();
        let selection_label =
            t!(l, "region-selection", width = r.width, height = r.height).into_owned();
        root = root.child(
            div()
                .id("region-selection")
                .debug_selector(|| "region-selection".to_string())
                .role(gpui::Role::Group)
                .aria_label(selection_label)
                .absolute()
                .left(pt(r.x))
                .top(pt(r.y))
                .w(pt(r.width))
                .h(pt(r.height))
                .rounded(corner_radius)
                .border(metrics::SPACE_1)
                .border_color(colors.border_focused)
                .cursor(gpui_cursor(RegionCursor::Move))
                .child(
                    div()
                        .id("region-size")
                        .debug_selector(|| "region-size".to_string())
                        .absolute()
                        .top(metrics::SPACE_3)
                        .left(metrics::SPACE_3)
                        .px(metrics::SPACE_3)
                        .py(metrics::SPACE_1)
                        .rounded(metrics::radius_sm())
                        .bg(colors.elevated_surface_background)
                        .text_color(colors.text)
                        .text_size(metrics::font_size_xs())
                        .font_weight(metrics::font_weight_medium())
                        .child(size),
                ),
        );

        // The eight handles, edges first so corners win overlaps (the model's
        // order is corners first; drawn last = on top). Each is a transparent
        // hit area of the model's grab size with the visible dot centred in it.
        let (gx, gy) = handle_grab(r);
        // A corner's dot moves in to the middle of its arc, so it stays on
        // the rounded outline; the hit area stays on the model's corner.
        let arc = radius * (1.0 - std::f32::consts::FRAC_1_SQRT_2);
        for (i, h) in Handle::ALL.into_iter().enumerate().rev() {
            let (hx, hy) = h.at(r);
            let corner = (h.moves_left() || h.moves_right()) && (h.moves_top() || h.moves_bottom());
            let inward = |low: bool| match (corner, low) {
                (false, _) => 0.0,
                (true, true) => arc,
                (true, false) => -arc,
            };
            root = root.child(
                div()
                    .id(("region-handle", i))
                    .absolute()
                    .left(ptf(hx - gx))
                    .top(ptf(hy - gy))
                    .w(ptf(gx * 2.0))
                    .h(ptf(gy * 2.0))
                    .flex()
                    .items_center()
                    .justify_center()
                    .cursor(gpui_cursor(h.cursor()))
                    .child(
                        div()
                            .debug_selector(move || format!("region-dot-{h:?}"))
                            .relative()
                            .left(ptf(inward(h.moves_left())))
                            .top(ptf(inward(h.moves_top())))
                            .size(metrics::SPACE_4)
                            .rounded(metrics::radius_xs())
                            .border(metrics::border_width_hairline())
                            .border_color(colors.background)
                            .bg(colors.border_focused),
                    ),
            );
        }

        // While a drag is on, one full-size layer holds the drag's cursor
        // when the pointer leaves the handle. It has no listeners, so the
        // root still gets every move and up.
        if self.selection.dragging() {
            root = root.child(
                div()
                    .id("region-drag-cursor")
                    .absolute()
                    .inset_0()
                    .cursor(gpui_cursor(self.selection.cursor_at(0.0, 0.0))),
            );
        }

        // The toolbar sits in a full-width row on the side of the frame with
        // room (below, else above, else inside at the bottom), anchored to the
        // frame's edge so its own size never matters, and aligned to the
        // frame's right edge (its left edge when the frame ends in the left
        // half). It waits while a drag is on, so it never stalls the drag nor
        // covers a handle being pulled.
        if self.selection.dragging() {
            return root;
        }
        let this = cx.entity();
        let (confirm, cancel) = (this.clone(), this);
        // The least a side needs to hold a row: a control plus its padding.
        let room = (metrics::SPACE_11 + metrics::SPACE_5).as_f32() as u32;
        let (below, above) = (dh.saturating_sub(bottom), r.y);
        let toolbar = div()
            .id("region-toolbar")
            .debug_selector(|| "region-toolbar".to_string())
            .role(gpui::Role::Toolbar)
            .aria_label(t!(l, "region-toolbar").into_owned())
            .flex()
            .flex_shrink_0()
            .items_center()
            .gap(metrics::SPACE_4)
            .p(metrics::SPACE_3)
            .rounded(metrics::radius_md())
            .border(metrics::border_width_hairline())
            .border_color(colors.border)
            .bg(colors.elevated_surface_background)
            .shadow(crate::controls::shadow(crate::controls::Shadow::Lg))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(on_activate_app(
                button(
                    "region-cancel",
                    t!(l, "share-cancel").into_owned(),
                    ButtonKind::Secondary,
                    true,
                    &colors,
                )
                .debug_selector(|| "region-cancel".to_string()),
                move |_, cx| {
                    cancel.update(cx, |_, cx| cx.emit(RegionOverlayEvent::Cancel));
                },
            ))
            .child(on_activate_app(
                button(
                    "region-share",
                    t!(l, "share-start-none").into_owned(),
                    ButtonKind::Primary,
                    true,
                    &colors,
                )
                .debug_selector(|| "region-share".to_string()),
                move |_, cx| {
                    confirm.update(cx, |this, cx| this.input(RegionInput::Confirm, cx));
                },
            ));
        let side = metrics::SPACE_4.as_f32();
        let inside = below < room && above < room;
        // Inside, the row keeps clear of the handles on the frame's edges.
        let inset = if inside { handle_slop() } else { side };
        let mut row = div().absolute().left_0().right_0().flex();
        row = if below >= room {
            row.top(pt(bottom)).bottom_0().items_start().pt(ptf(side))
        } else if above >= room {
            row.top_0().h(pt(r.y)).items_end().pb(ptf(side))
        } else {
            row.top(pt(r.y))
                .bottom(pt(below))
                .items_end()
                .pb(ptf(inset))
        };
        // Inside the frame the toolbar also keeps off the handles at its sides.
        let pad = |gap: u32| ptf((gap as f32 + if inside { handle_slop() } else { 0.0 }).max(side));
        row = if right * 2 >= dw {
            row.justify_end().pr(pad(dw - right))
        } else {
            row.justify_start().pl(pad(r.x))
        };
        root.child(row.child(toolbar))
    }
}
