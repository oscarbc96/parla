//! Unread badges and sidebar rows move (`docs/design/motion.md`): a new badge
//! pops in, a cleared one shrinks as it fades and the rail's unread bar only
//! fades. The scale is paint only, so layout and hit area stay. Each moving
//! badge or label is its own small view, so a run draws only that view again,
//! not the sidebar around it: its frames keep their layout, which is what lets
//! GPUI Fast draw a view in a `uniform_list` row on its own (Parla's patch
//! `0013`). A frame that changes the layout draws the sidebar too, as when a
//! cleared badge gives up its room. A row is also drawn alone only while the
//! sidebar has no scroll layer: right after scrolling, a moving badge may draw
//! the whole sidebar for a while. A view is made when the state changes,
//! never under [`crate::motion::still`], and is dropped at the next change
//! after it ends; a row without one draws the plain element.

use std::collections::HashMap;
use std::time::Duration;

use gpui::{
    AnyElement, App, AppContext as _, Bounds, Context, Div, Element, ElementId, Entity,
    GlobalElementId, Hsla, InspectorElementId, InteractiveElement as _, IntoElement, LayoutId,
    ParentElement as _, Pixels, Render, SharedString, Styled as _, Window, div, point,
    prelude::FluentBuilder as _, px,
};
use settings::WorkspaceKey;
use themes::metrics::{self, duration_base, duration_fast};
use themes::{ActiveTheme as _, color, parla_tokens};
use web_time::Instant;

use crate::rail::{RailItem, RailWorkspace};

/// The share of its size a new badge pops from.
const POP_FROM: f32 = 0.6;
/// The share of its size a cleared badge shrinks to as it fades.
const SHRINK_TO: f32 = 0.8;

/// What happened to a badge.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum BadgeChange {
    /// None to some: fades and pops in.
    Appear,
    /// The count went up: the number crossfades with a rise.
    Count,
    /// Read: shrinks and fades out.
    Clear,
}

impl BadgeChange {
    /// What a count going from `from` to `to` does; `None` changes at once.
    pub(crate) fn of(from: u32, to: u32) -> Option<Self> {
        match (from, to) {
            (0, 1..) => Some(Self::Appear),
            (1.., 0) => Some(Self::Clear),
            _ if to > from => Some(Self::Count),
            _ => None,
        }
    }

    fn duration(self) -> Duration {
        match self {
            Self::Appear => duration_base(),
            Self::Count | Self::Clear => duration_fast(),
        }
    }

    fn ease(self, t: f32) -> f32 {
        let curve = match self {
            Self::Clear => metrics::easing_exit(),
            Self::Appear | Self::Count => metrics::easing_standard(),
        };
        metrics::cubic_bezier(curve, t)
    }
}

/// One run of an animation, on the app's clock, so it never runs again when
/// its element is drawn anew.
#[derive(Clone, Copy)]
struct Run {
    started: Instant,
    duration: Duration,
}

impl Run {
    fn new(duration: Duration, cx: &App) -> Self {
        Self {
            started: cx.background_executor().now(),
            duration,
        }
    }

    fn done(&self, cx: &App) -> bool {
        cx.background_executor().now() - self.started >= self.duration
    }

    /// Where it stands, 0 to 1; asks for the next frame while short of 1.
    fn step(&self, window: &mut Window, cx: &App) -> f32 {
        let elapsed = cx.background_executor().now() - self.started;
        if crate::motion::still(cx) || elapsed >= self.duration {
            return 1.0;
        }
        window.request_animation_frame();
        elapsed.as_secs_f32() / self.duration.as_secs_f32()
    }
}

/// Which badge is drawn.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Look {
    Sidebar,
    Rail,
    /// The rail's unread bar.
    RailBar,
}

/// The sidebar row's mention pill, without its number. A resting row draws it,
/// so it carries no debug selector: one allocates on every redraw under test.
pub(crate) fn sidebar_pill(cx: &App) -> Div {
    let tokens = parla_tokens(cx.theme());
    div()
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .min_w(metrics::SPACE_7)
        .h(metrics::text_rows(
            metrics::SPACE_7,
            &[metrics::font_size_xs()],
        ))
        .px(metrics::SPACE_3)
        .rounded(metrics::radius_full())
        .bg(cx.theme().status().error)
        .text_color(tokens.danger_text)
        .text_size(metrics::font_size_xs())
        .font_weight(metrics::font_weight_bold())
}

/// The rail tile's mention badge, without its number.
pub(crate) fn rail_pill(cx: &App) -> Div {
    let tokens = parla_tokens(cx.theme());
    div()
        .debug_selector(|| "rail-mentions".into())
        .absolute()
        .right(metrics::SPACE_2)
        .top(-metrics::SPACE_2)
        .min_w(metrics::scaled_box(metrics::SPACE_6, themes::FontSize::Xs3))
        .h(metrics::scaled_box(metrics::SPACE_6, themes::FontSize::Xs3))
        .px(metrics::SPACE_2)
        .flex()
        .items_center()
        .justify_center()
        .rounded(metrics::radius_full())
        .border(metrics::border_width_strong())
        .border_color(tokens.sidebar_rail)
        .bg(cx.theme().status().error)
        .text_color(tokens.danger_text)
        .text_size(metrics::font_size_3xs())
        .font_weight(metrics::font_weight_bold())
}

/// The rail tile's unread bar.
pub(crate) fn rail_bar(cx: &App) -> Div {
    div()
        .debug_selector(|| "rail-unread".into())
        .absolute()
        .left_0()
        .w(metrics::SPACE_2)
        .h(metrics::SPACE_4)
        .rounded_r(metrics::SPACE_2)
        .bg(parla_tokens(cx.theme()).sidebar_muted)
}

pub(crate) fn rail_label(mentions: u32) -> SharedString {
    if mentions > 99 {
        "99+".into()
    } else {
        mentions.to_string().into()
    }
}

/// A badge while it moves.
pub struct BadgeMotion {
    look: Look,
    change: BadgeChange,
    /// The number before and after; a cleared badge keeps showing `old`.
    old: SharedString,
    new: SharedString,
    run: Run,
    progress: f32,
    renders: usize,
}

impl BadgeMotion {
    pub(crate) fn new(
        look: Look,
        change: BadgeChange,
        old: SharedString,
        new: SharedString,
        cx: &mut App,
    ) -> Entity<Self> {
        let run = Run::new(change.duration(), cx);
        cx.new(|_| Self {
            look,
            change,
            old,
            new,
            run,
            progress: 0.0,
            renders: 0,
        })
    }

    pub fn change(&self) -> BadgeChange {
        self.change
    }

    /// Where it stood when last drawn, 0 to 1.
    pub fn progress(&self) -> f32 {
        self.progress
    }

    /// How many times it was drawn.
    pub fn renders(&self) -> usize {
        self.renders
    }

    pub(crate) fn done(&self, cx: &App) -> bool {
        self.run.done(cx)
    }

    /// `el` painted at `factor` of its size about its middle. The rail's bar
    /// is not a badge: it only fades.
    fn scaled(&self, el: Div, factor: f32) -> Div {
        match self.look {
            Look::Sidebar | Look::Rail => el.scale(factor, point(0.5, 0.5)),
            Look::RailBar => el,
        }
    }

    fn base(&self, cx: &App) -> Div {
        match self.look {
            Look::Sidebar => sidebar_pill(cx).debug_selector(|| "sidebar-mentions".into()),
            Look::Rail => rail_pill(cx),
            Look::RailBar => rail_bar(cx),
        }
    }
}

impl Render for BadgeMotion {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.renders += 1;
        self.progress = self.run.step(window, cx);
        let done = self.progress >= 1.0;
        let t = self.change.ease(self.progress);
        match self.change {
            BadgeChange::Appear => {
                let el = self
                    .base(cx)
                    .opacity(t)
                    .when(self.look != Look::RailBar, |d| d.child(self.new.clone()));
                // The curve can end a hair short of 1: at rest, set no scale.
                if done {
                    el
                } else {
                    let pop = metrics::cubic_bezier(metrics::easing_pop(), self.progress);
                    self.scaled(el, POP_FROM + (1.0 - POP_FROM) * pop)
                }
            }
            BadgeChange::Clear => {
                // Gone: out of flow, so it holds no gap in the row either.
                if done {
                    return div().absolute();
                }
                let el = self
                    .base(cx)
                    .opacity(1.0 - t)
                    .when(self.look != Look::RailBar, |d| d.child(self.old.clone()));
                self.scaled(el, 1.0 - (1.0 - SHRINK_TO) * t)
            }
            BadgeChange::Count => self.base(cx).child(
                div()
                    .relative()
                    .child(Shift {
                        dy: metrics::SPACE_2 * (1.0 - t),
                        child: div().opacity(t).child(self.new.clone()).into_any_element(),
                    })
                    .child(
                        div()
                            .absolute()
                            .top_0()
                            .left_0()
                            .right_0()
                            .flex()
                            .justify_center()
                            .opacity(1.0 - t)
                            .when(done, |d| d.invisible())
                            .child(self.old.clone()),
                    ),
            ),
        }
    }
}

/// Draws `child` `dy` below its place without laying anything out again.
struct Shift {
    dy: Pixels,
    child: AnyElement,
}

impl Element for Shift {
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

/// A sidebar row's name while its colour fades to the unread one.
pub struct LabelMotion {
    ix: usize,
    text: SharedString,
    /// The label takes the row's free width (no status emoji beside it).
    grow: bool,
    run: Run,
    progress: f32,
}

impl LabelMotion {
    pub(crate) fn new(ix: usize, text: SharedString, grow: bool, cx: &mut App) -> Entity<Self> {
        let run = Run::new(duration_fast(), cx);
        cx.new(|_| Self {
            ix,
            text,
            grow,
            run,
            progress: 0.0,
        })
    }

    /// The row moved or was renamed while the fade ran.
    pub(crate) fn place(&mut self, ix: usize, text: SharedString, grow: bool) {
        (self.ix, self.text, self.grow) = (ix, text, grow);
    }

    pub fn progress(&self) -> f32 {
        self.progress
    }

    pub(crate) fn done(&self, cx: &App) -> bool {
        self.run.done(cx)
    }
}

// design: allow a return type, not a colour literal; both ends come from the theme
fn mix(from: Hsla, to: Hsla, t: f32) -> Hsla {
    let (a, b) = (color::hsla_to_rgba(from), color::hsla_to_rgba(to));
    let at = |a: f32, b: f32| a + (b - a) * t;
    color::rgb_to_hsla(gpui::Rgba {
        r: at(a.r, b.r),
        g: at(a.g, b.g),
        b: at(a.b, b.b),
        a: at(a.a, b.a),
    })
}

/// The name of the sidebar row at `ix`: one line, cut with an ellipsis.
pub(crate) fn row_label(ix: usize, text: SharedString) -> gpui::Stateful<Div> {
    div()
        .id(("sidebar-label", ix))
        .debug_selector(move || format!("sidebar-label-{ix}"))
        .min_w_0()
        .overflow_hidden()
        .whitespace_nowrap()
        .text_ellipsis()
        .child(text)
}

impl Render for LabelMotion {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.progress = self.run.step(window, cx);
        let tokens = parla_tokens(cx.theme());
        let t = metrics::cubic_bezier(metrics::easing_standard(), self.progress);
        row_label(self.ix, self.text.clone())
            .text_color(mix(tokens.sidebar_text, tokens.sidebar_text_strong, t))
            .when(self.grow, |d| d.flex_1())
    }
}

/// The rail's moving badges. The host keeps one and calls [`RailMotion::sync`]
/// with the rail it is about to draw.
#[derive(Default)]
pub struct RailMotion {
    /// What each workspace's tile showed: mentions, unread, active.
    seen: HashMap<WorkspaceKey, (u32, bool, bool)>,
    badges: HashMap<WorkspaceKey, Entity<BadgeMotion>>,
    bars: HashMap<WorkspaceKey, Entity<BadgeMotion>>,
}

impl RailMotion {
    /// Starts what changed since the last call. A workspace seen for the
    /// first time, or not `loaded` (its sync is not done), is drawn as it is.
    /// One that is gone is forgotten.
    pub fn sync(
        &mut self,
        items: &[RailItem],
        loaded: &dyn Fn(&WorkspaceKey, &App) -> bool,
        cx: &mut App,
    ) {
        let still = crate::motion::still(cx);
        // Scanned, not collected: this runs on every draw of the window.
        let listed = |key: &WorkspaceKey| {
            items.iter().any(|item| match item {
                RailItem::Workspace(w) => w.key == *key,
                RailItem::Org { children, .. } => children.iter().any(|w| w.key == *key),
            })
        };
        self.seen.retain(|k, _| listed(k));
        self.badges.retain(|k, _| listed(k));
        self.bars.retain(|k, _| listed(k));
        for item in items {
            match item {
                RailItem::Workspace(w) => self.tile(w, loaded, still, cx),
                RailItem::Org { children, .. } => {
                    for w in children {
                        self.tile(w, loaded, still, cx);
                    }
                }
            }
        }
    }

    fn tile(
        &mut self,
        w: &RailWorkspace,
        loaded: &dyn Fn(&WorkspaceKey, &App) -> bool,
        still: bool,
        cx: &mut App,
    ) {
        if !loaded(&w.key, cx) {
            self.seen.remove(&w.key);
            self.badges.remove(&w.key);
            self.bars.remove(&w.key);
            return;
        }
        let now = (w.mentions, w.unread, w.active);
        let was = self.seen.get(&w.key).copied();
        if was == Some(now) {
            return;
        }
        self.seen.insert(w.key.clone(), now);
        let Some((mentions, unread, active)) = was else {
            return;
        };
        if still {
            self.badges.remove(&w.key);
            self.bars.remove(&w.key);
            return;
        }
        // Past 99 the label stays "99+": nothing changes on screen.
        if mentions != w.mentions && rail_label(mentions) != rail_label(w.mentions) {
            match BadgeChange::of(mentions, w.mentions) {
                Some(change) => {
                    let b = BadgeMotion::new(
                        Look::Rail,
                        change,
                        rail_label(mentions),
                        rail_label(w.mentions),
                        cx,
                    );
                    self.badges.insert(w.key.clone(), b);
                }
                None => {
                    self.badges.remove(&w.key);
                }
            }
        }
        // Switching workspaces hides or shows the bar at once: no news.
        if active != w.active {
            self.bars.remove(&w.key);
        } else if unread != w.unread && !w.active {
            let change = if w.unread {
                BadgeChange::Appear
            } else {
                BadgeChange::Clear
            };
            let b = BadgeMotion::new(
                Look::RailBar,
                change,
                SharedString::default(),
                SharedString::default(),
                cx,
            );
            self.bars.insert(w.key.clone(), b);
        }
    }

    /// The mention badge of `key` while it moves (ended ones draw their end).
    pub fn badge(&self, key: &WorkspaceKey) -> Option<Entity<BadgeMotion>> {
        self.badges.get(key).cloned()
    }

    /// The unread bar of `key` while it moves.
    pub fn unread_bar(&self, key: &WorkspaceKey) -> Option<Entity<BadgeMotion>> {
        self.bars.get(key).cloned()
    }
}
