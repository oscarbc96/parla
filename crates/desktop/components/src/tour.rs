//! First-run tour (board FirstRunTour): coach marks over the main window,
//! each with a spotlight on the part it explains. The host shows it once,
//! after the first sync, and remembers when it was skipped or finished.

use std::{cell::Cell, rc::Rc};

use gpui::{
    App, Bounds, Context, Div, ElementId, EntityId, EventEmitter, FocusHandle, Focusable, Hsla,
    IntoElement, KeyDownEvent, Pixels, Point, Render, Window, div, point, prelude::*,
};
use themes::{ActiveTheme, metrics, parla_tokens};

use crate::controls::{ButtonKind, button_small, icon_button, on_activate};

/// Where the parts the tips point at sit in the window.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TourLayout {
    /// Height of the titlebar above the rail and sidebar.
    pub top: Pixels,
    pub rail: Pixels,
    pub sidebar: Pixels,
}

impl Default for TourLayout {
    fn default() -> Self {
        Self {
            top: metrics::SPACE_0,
            rail: metrics::layout_rail(),
            sidebar: metrics::layout_sidebar(),
        }
    }
}

/// The painted bounds of the parts the tips point at. The host wraps each part
/// with [`TourTargets::track`]; the tour spotlights those bounds, so banners and
/// status lines below the columns are never covered.
#[derive(Clone, Default)]
pub struct TourTargets {
    sidebar: Rc<Cell<Option<Bounds<Pixels>>>>,
    rail: Rc<Cell<Option<Bounds<Pixels>>>>,
    rail_add: Rc<Cell<Option<Bounds<Pixels>>>>,
    tour: Rc<Cell<Option<EntityId>>>,
}

impl gpui::Global for TourTargets {}

/// Which part a [`TourTargets::track`] call measures.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TourPart {
    Sidebar,
    Rail,
    /// The rail's "+" tile, the last thing the rail tip rings.
    RailAdd,
}

impl TourTargets {
    fn cell(&self, part: TourPart) -> &Rc<Cell<Option<Bounds<Pixels>>>> {
        match part {
            TourPart::Sidebar => &self.sidebar,
            TourPart::Rail => &self.rail,
            TourPart::RailAdd => &self.rail_add,
        }
    }

    /// Forgets the tour and the measured bounds (the tour was dismissed).
    pub fn clear(&self) {
        self.tour.set(None);
        self.sidebar.set(None);
        self.rail.set(None);
        self.rail_add.set(None);
    }

    /// Whether a tour is measuring these targets.
    pub fn is_active(&self) -> bool {
        self.tour.get().is_some()
    }

    /// The last painted bounds of `part`.
    pub fn bounds(&self, part: TourPart) -> Option<Bounds<Pixels>> {
        self.cell(part).get()
    }

    /// Records the painted bounds of `el` as `part`, and redraws the tour when
    /// they change (no timer: only a layout change repaints it).
    pub fn track(&self, part: TourPart, el: impl IntoElement) -> Div {
        // A wrapper sized by `el`, so its bounds include `el`'s own border.
        div().relative().h_full().child(el).child(self.probe(part))
    }

    /// A child of a relatively positioned element that records its bounds as
    /// `part`, without a wrapper.
    pub fn probe(&self, part: TourPart) -> impl IntoElement + use<> {
        let cell = self.cell(part).clone();
        let tour = self.tour.clone();
        gpui::canvas(
            |_, _, _| (),
            move |bounds, _, _, cx| {
                if cell.replace(Some(bounds)) != Some(bounds)
                    && let Some(id) = tour.get()
                {
                    cx.notify(id);
                }
            },
        )
        .absolute()
        .top_0()
        .left_0()
        .size_full()
    }
}

/// The shortcuts the tips name, as the keymap binds them ("" when unbound).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TourKeys {
    pub workspace_first: String,
    pub workspace_last: String,
    pub switcher: String,
    pub shortcuts: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TourEvent {
    /// Skipped, closed or finished: the host forgets the tour for good.
    Dismissed,
}

/// The parts the tips point at, in order.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Target {
    Sidebar,
    Rail,
    /// No part of the window: the card sits in the middle.
    None,
}

const TIPS: [Target; 4] = [Target::Sidebar, Target::Rail, Target::None, Target::None];

/// Where the spotlight and the coach card are drawn.
#[derive(Clone, Copy)]
struct Spot {
    ring: Option<(Pixels, Pixels, Pixels, Pixels)>,
    card: Point<Pixels>,
}

impl Spot {
    /// The place `t` of the way from `from` to `self`.
    fn from(self, from: Spot, t: f32) -> Spot {
        let mix = |a: Pixels, b: Pixels| b + (a - b) * (1.0 - t);
        Spot {
            ring: match (from.ring, self.ring) {
                (Some(a), Some(b)) => {
                    Some((mix(a.0, b.0), mix(a.1, b.1), mix(a.2, b.2), mix(a.3, b.3)))
                }
                _ => self.ring,
            },
            card: point(mix(from.card.x, self.card.x), mix(from.card.y, self.card.y)),
        }
    }
}

pub struct Tour {
    tip: usize,
    /// The last painted place, and the one the card is moving away from.
    drawn: Option<Spot>,
    /// The coach card's height as last laid out: it has no fixed one.
    card_height: Rc<Cell<Pixels>>,
    from: Option<Spot>,
    /// Counts tip changes: each one is a new movement.
    moves: usize,
    layout: TourLayout,
    keys: TourKeys,
    targets: TourTargets,
    focus: FocusHandle,
}

impl EventEmitter<TourEvent> for Tour {}

impl Tour {
    pub fn new(layout: TourLayout, cx: &mut Context<Self>) -> Self {
        Self {
            tip: 0,
            drawn: None,
            card_height: Rc::new(Cell::new(metrics::LAYOUT_COACH_HEIGHT)),
            from: None,
            moves: 0,
            layout,
            keys: TourKeys::default(),
            targets: TourTargets::default(),
            focus: cx.focus_handle(),
        }
    }

    pub fn with_keys(mut self, keys: TourKeys) -> Self {
        self.keys = keys;
        self
    }

    /// Spotlights the host's measured bounds instead of the layout numbers.
    pub fn with_targets(mut self, targets: TourTargets, cx: &Context<Self>) -> Self {
        targets.tour.set(Some(cx.entity_id()));
        self.targets = targets;
        self
    }

    /// The spotlight rectangle of the tip shown: x, y, width, height.
    pub fn spotlight(&self, view_height: Pixels) -> Option<(Pixels, Pixels, Pixels, Pixels)> {
        let l = self.layout;
        let measured = |part| {
            self.targets
                .bounds(part)
                .map(|b| (b.origin.x, b.origin.y, b.size.width, b.size.height))
        };
        match TIPS[self.tip] {
            Target::Sidebar => measured(TourPart::Sidebar).or(Some((
                l.rail,
                l.top,
                l.sidebar,
                view_height - l.top,
            ))),
            Target::Rail => measured(TourPart::Rail).or(Some((
                metrics::SPACE_0,
                l.top,
                l.rail,
                view_height - l.top,
            ))),
            Target::None => None,
        }
    }

    pub fn focus_handle_for(&self) -> FocusHandle {
        self.focus.clone()
    }

    /// The tip shown, from 0.
    pub fn tip(&self) -> usize {
        self.tip
    }

    pub fn tips(&self) -> usize {
        TIPS.len()
    }

    /// The next tip; after the last one the tour ends.
    pub fn next(&mut self, cx: &mut Context<Self>) {
        if self.tip + 1 >= TIPS.len() {
            return self.skip(cx);
        }
        self.tip += 1;
        self.start_move(cx);
    }

    pub fn back(&mut self, cx: &mut Context<Self>) {
        if self.tip > 0 {
            self.tip -= 1;
            self.start_move(cx);
        }
    }

    fn start_move(&mut self, cx: &mut Context<Self>) {
        self.from = self.drawn;
        self.moves += 1;
        cx.notify();
    }

    /// Ends the tour (Skip tour, the close button, Escape, the last Done).
    pub fn skip(&mut self, cx: &mut Context<Self>) {
        cx.emit(TourEvent::Dismissed);
    }

    fn on_key_down(&mut self, ev: &KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        let k = &ev.keystroke;
        let m = &k.modifiers;
        if m.platform || m.control || m.alt || m.shift {
            return;
        }
        match k.key.as_str() {
            "escape" => self.skip(cx),
            "enter" | "right" => self.next(cx),
            "left" => self.back(cx),
            _ => return,
        }
        cx.stop_propagation();
    }

    /// Title and body of the current tip.
    fn text(&self, cx: &App) -> (String, String) {
        // The catalog's own word for "no shortcut", which its selectors match.
        let unbound = t!(cx, "tour-keys-unbound").into_owned();
        let none = |k: &str| {
            if k.is_empty() {
                unbound.clone()
            } else {
                k.to_string()
            }
        };
        let k = &self.keys;
        match self.tip {
            0 => (
                t!(cx, "tour-sidebar-title").into_owned(),
                t!(cx, "tour-sidebar-body").into_owned(),
            ),
            1 => (
                t!(cx, "tour-rail-title").into_owned(),
                t!(
                    cx,
                    "tour-rail-body",
                    first = none(&k.workspace_first),
                    last = none(&k.workspace_last)
                )
                .into_owned(),
            ),
            2 => (
                t!(cx, "tour-jump-title").into_owned(),
                t!(cx, "tour-jump-body", keys = none(&k.switcher)).into_owned(),
            ),
            _ => (
                t!(cx, "tour-keys-title").into_owned(),
                t!(cx, "tour-keys-body", keys = none(&k.shortcuts)).into_owned(),
            ),
        }
    }

    /// The coach card; `pointing` adds the caret aimed left at the spotlight.
    fn coach(&self, pointing: bool, cx: &mut Context<Self>) -> gpui::Stateful<Div> {
        let colors = *cx.theme().colors();
        let tokens = parla_tokens(cx.theme());
        let (title, body) = self.text(cx);
        let last = self.tip + 1 == TIPS.len();
        let mut dots = div().flex().items_center().gap(metrics::SPACE_3);
        for i in 0..TIPS.len() {
            let on = i == self.tip;
            dots = dots.child(
                div()
                    .h(metrics::LAYOUT_TOUR_DOT)
                    .w(if on {
                        metrics::LAYOUT_TOUR_DOT_ACTIVE
                    } else {
                        metrics::LAYOUT_TOUR_DOT
                    })
                    .rounded(metrics::radius_full())
                    .bg(if on {
                        tokens.signal
                    } else {
                        colors.border_strong
                    }),
            );
        }
        let this = cx.entity().downgrade();
        let close = icon_button(
            "tour-close",
            crate::icon::IconName::X,
            t!(cx, "tour-close").into_owned(),
            &colors,
            move |_, cx| {
                this.update(cx, |t, cx| t.skip(cx)).ok();
            },
        )
        .debug_selector(|| "tour-close".into());
        let skip = on_activate(
            button_small(
                "tour-skip",
                t!(cx, "tour-skip").into_owned(),
                ButtonKind::Secondary,
                &colors,
            )
            .border_color(gpui::transparent_black())
            .bg(gpui::transparent_black())
            .text_color(colors.text_muted)
            .debug_selector(|| "tour-skip".into()),
            cx,
            |this, _, cx| this.skip(cx),
        );
        let back = (self.tip > 0).then(|| {
            on_activate(
                button_small(
                    "tour-back",
                    t!(cx, "tour-back").into_owned(),
                    ButtonKind::Secondary,
                    &colors,
                )
                .debug_selector(|| "tour-back".into()),
                cx,
                |this, window, cx| {
                    window.focus(&this.focus, cx);
                    this.back(cx)
                },
            )
        });
        let next = on_activate(
            button_small(
                "tour-next",
                if last {
                    t!(cx, "tour-done").into_owned()
                } else {
                    t!(cx, "tour-next").into_owned()
                },
                ButtonKind::Primary,
                &colors,
            )
            .debug_selector(|| "tour-next".into()),
            cx,
            |this, window, cx| {
                window.focus(&this.focus, cx);
                this.next(cx)
            },
        );
        div()
            .id("tour-coach")
            .debug_selector(|| "tour-coach".into())
            // Only the card holds the tour's focus (Escape, arrows); the rest
            // of the window stays the app's.
            .key_context("Tour")
            .track_focus(&self.focus)
            .on_key_down(cx.listener(Self::on_key_down))
            .flex()
            .flex_col()
            .gap(metrics::SPACE_3)
            .w(metrics::LAYOUT_COACH_WIDTH)
            .p(metrics::LAYOUT_COACH_PAD)
            .pb(metrics::LAYOUT_COACH_PAD_BOTTOM)
            .relative()
            .rounded(metrics::LAYOUT_TOUR_RADIUS)
            .border(metrics::border_width_hairline())
            .border_color(colors.border)
            .bg(colors.elevated_surface_background)
            .text_color(colors.text)
            .shadow(crate::controls::shadow(crate::controls::Shadow::Lg))
            .occlude()
            .when(pointing, |d| {
                d.child(caret(colors.elevated_surface_background, colors.border))
            })
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(metrics::SPACE_4)
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .h(metrics::text_rows(
                                metrics::LAYOUT_ICON_BUTTON_SM,
                                &[metrics::font_size_xs()],
                            ))
                            .px(metrics::SPACE_4)
                            .rounded(metrics::radius_full())
                            .bg(colors.accent_soft)
                            .text_color(tokens.accent_soft_text)
                            .text_size(metrics::font_size_xs())
                            .font_weight(metrics::font_weight_semibold())
                            .child(
                                t!(cx, "tour-tip", tip = self.tip + 1, total = TIPS.len())
                                    .into_owned(),
                            ),
                    )
                    .child(div().flex_1())
                    .child(close),
            )
            .child(
                div()
                    .text_size(metrics::font_size_lg())
                    .font_weight(metrics::font_weight_semibold())
                    .child(title),
            )
            .child(
                div()
                    .text_size(metrics::font_size_sm())
                    .text_color(colors.text_muted)
                    .child(body_with_caps(
                        &body,
                        &[
                            &self.keys.workspace_first,
                            &self.keys.workspace_last,
                            &self.keys.switcher,
                            &self.keys.shortcuts,
                        ],
                        &colors,
                        cx,
                    )),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(metrics::SPACE_4)
                    .mt(metrics::SPACE_5)
                    .child(dots)
                    .child(div().flex_1())
                    .child(skip)
                    .children(back)
                    .child(next),
            )
    }
}

/// A tip body: the words as text, and every shortcut in it as a key cap.
fn body_with_caps(body: &str, keys: &[&String], colors: &themes::ThemeColors, cx: &App) -> Div {
    let mut row = div().flex().flex_wrap().items_center();
    let mut caps = 0usize;
    for (i, word) in body.split_whitespace().enumerate() {
        if i > 0 {
            row = row.child(div().child("\u{a0}"));
        }
        let key = keys
            .iter()
            .map(|k| k.as_str())
            .find(|k| !k.is_empty() && word.starts_with(*k));
        let rest = match key {
            Some(k) => {
                let ix = caps;
                caps += 1;
                row = row.child(
                    crate::keycap::kbd(k.into(), colors.border, colors.text_muted, cx)
                        .debug_selector(move || format!("tour-key-{ix}"))
                        .bg(colors.surface_background),
                );
                &word[k.len()..]
            }
            None => word,
        };
        if !rest.is_empty() {
            row = row.child(div().child(rest.to_string()));
        }
    }
    row
}

/// The coach mark's caret (board FirstRunTour `.coach::before`, a 14px square
/// turned 45 degrees): a triangle out of the card's left edge, in the card's
/// ground with its two outer edges in the border colour. GPUI cannot rotate a
/// div, so it is painted as a path. It reaches a hairline into the card so it
/// covers the card's border where they meet.
fn caret(ground: Hsla, edge: Hsla) -> impl IntoElement {
    // Half the square's diagonal: how far the turned square sticks out.
    let reach = metrics::LAYOUT_TOUR_CARET * std::f32::consts::FRAC_1_SQRT_2;
    gpui::canvas(
        |_, _, _| (),
        move |bounds: Bounds<Pixels>, _, window: &mut Window, _| {
            let o = bounds.origin;
            let base = o.x + bounds.size.width;
            let top = point(base, o.y);
            let tip = point(o.x, o.y + bounds.size.height / 2.0);
            let bottom = point(base, o.y + bounds.size.height);
            let mut fill = gpui::PathBuilder::fill();
            fill.move_to(top);
            fill.line_to(tip);
            fill.line_to(bottom);
            fill.close();
            if let Ok(path) = fill.build() {
                window.paint_path(path, ground);
            }
            let mut line = gpui::PathBuilder::stroke(themes::metrics::border_width_hairline());
            line.move_to(top);
            line.line_to(tip);
            line.line_to(bottom);
            if let Ok(path) = line.build() {
                window.paint_path(path, edge);
            }
        },
    )
    .absolute()
    // The board's square sits 8px out and 40px down; its centre is 47px down.
    .left(-reach)
    .top(metrics::SPACE_10 + metrics::LAYOUT_TOUR_CARET / 2.0 - reach)
    .w(reach + themes::metrics::border_width_hairline())
    .h(reach * 2.0)
}

/// Keeps a card of `size` starting at `at` inside `0..limit`, with a margin.
fn clamp_axis(at: Pixels, size: Pixels, limit: Pixels) -> Pixels {
    let max = (limit - size - metrics::SPACE_6).max(metrics::SPACE_6);
    at.min(max).max(metrics::SPACE_0)
}

impl Focusable for Tour {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for Tour {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let tokens = parla_tokens(cx.theme());
        let colors = *cx.theme().colors();
        let view = window.viewport_size();
        // Board FirstRunTour: the rail tip rings the workspace stack only.
        let ring = self.spotlight(view.height).map(|(x, y, w, h)| {
            let h = if TIPS[self.tip] == Target::Rail {
                match self.targets.bounds(TourPart::RailAdd) {
                    // Down to the "+" tile, however many workspaces sit above it.
                    Some(add) => h.min(add.bottom() + metrics::SPACE_4 - y),
                    None => h.min(metrics::LAYOUT_TOUR_SPOTLIGHT_HEIGHT),
                }
            } else {
                h
            };
            (x, y, w, h)
        });
        // The centred card is laid out by flex; this is where that lands.
        let centre = point(
            (view.width - metrics::LAYOUT_COACH_WIDTH) / 2.0,
            (view.height - self.card_height.get()) / 2.0,
        );
        // The card never covers the stepper pill above it.
        let below_stepper = metrics::LAYOUT_HEADER + metrics::layout_row_cozy() + metrics::SPACE_4;
        let target = Spot {
            ring,
            card: ring.map_or(centre, |(x, y, w, _)| {
                point(
                    clamp_axis(
                        x + w + metrics::SPACE_6,
                        metrics::LAYOUT_COACH_WIDTH,
                        view.width,
                    ),
                    clamp_axis(
                        y + metrics::SPACE_9,
                        metrics::LAYOUT_COACH_HEIGHT,
                        view.height,
                    )
                    .max(below_stepper),
                )
            }),
        };
        let from = self.from.filter(|_| !crate::motion::still(cx));
        let drawn = match from {
            Some(from) => {
                let id = ElementId::NamedInteger("tour-move".into(), self.moves as u64);
                let t = crate::motion::presence(id, true, cx)
                    .sample(window, cx)
                    .progress;
                if t >= 1.0 {
                    self.from = None;
                }
                target.from(from, t.min(1.0))
            }
            None => target,
        };
        self.drawn = Some(drawn);
        let spot = drawn.ring;
        let scrim = |x: Pixels, y: Pixels, w: Pixels, h: Pixels| {
            div()
                .absolute()
                .left(x)
                .top(y)
                .w(w.max(metrics::SPACE_0))
                .h(h.max(metrics::SPACE_0))
                .bg(tokens.bg_overlay)
        };
        // Board FirstRunTour: the setup stepper floats at the top centre while
        // the tour runs (step 6, the last one). It is painted under the coach
        // card, so a card near the top keeps its text readable.
        let pill = div()
            .debug_selector(|| "tour-stepper".into())
            .absolute()
            .top(metrics::LAYOUT_HEADER)
            .left_0()
            .w(view.width)
            .flex()
            .justify_center()
            .child(
                div()
                    .flex()
                    .items_center()
                    .h(metrics::layout_row_cozy())
                    .px(metrics::SPACE_6)
                    .rounded(metrics::radius_full())
                    .border(metrics::border_width_hairline())
                    .border_color(colors.border)
                    .bg(colors.elevated_surface_background)
                    .shadow(crate::controls::shadow(crate::controls::Shadow::Sm))
                    .child(crate::onboarding::stepper(
                        crate::onboarding::STEPS,
                        crate::onboarding::STEPS,
                        cx,
                    )),
            );
        let mut root = div()
            .id("tour")
            .debug_selector(|| "tour".into())
            .absolute()
            // A hint card, not a modal: clicks outside the card reach the app
            // underneath, so the user can click into an input and type.
            .inset_0();
        let measured = self.card_height.clone();
        let coach = div()
            .on_children_prepainted(move |bounds, _, _| {
                if let Some(card) = bounds.first() {
                    measured.set(card.size.height);
                }
            })
            .child(self.coach(spot.is_some(), cx));
        match spot {
            Some((x, y, w, h)) => {
                let right = x + w;
                root = root
                    .child(scrim(metrics::SPACE_0, metrics::SPACE_0, view.width, y))
                    .child(scrim(metrics::SPACE_0, y, x, h))
                    .child(scrim(right, y, view.width - right, h))
                    .child(scrim(
                        metrics::SPACE_0,
                        y + h,
                        view.width,
                        view.height - y - h,
                    ))
                    .child(
                        div()
                            .debug_selector(|| "tour-spotlight".into())
                            .absolute()
                            .left(x)
                            .top(y)
                            .w(w)
                            .h(h)
                            .rounded(metrics::LAYOUT_TOUR_RADIUS)
                            .border(metrics::border_width_accent())
                            .border_color(tokens.signal),
                    )
                    .child(pill)
                    .child(
                        div()
                            .absolute()
                            .left(drawn.card.x)
                            .top(drawn.card.y)
                            .child(coach),
                    );
            }
            None => {
                let off = drawn.card - centre;
                root = root
                    .child(
                        div()
                            .absolute()
                            .inset_0()
                            .flex()
                            .items_center()
                            .justify_center()
                            .bg(tokens.bg_overlay)
                            .child(div().relative().left(off.x).top(off.y).child(coach)),
                    )
                    .child(pill);
            }
        }
        root
    }
}
