//! A view in a row of a `uniform_list` that changes is drawn again on its own,
//! without the view that holds the list (the vendored GPUI Fast, patch 0013).
//! Where that would not be right the list is drawn again around it: a row that
//! asks for another size, a list that scrolls in the same frame, a scaled
//! popup. Every frame has to look like one drawn from scratch.

use std::cell::Cell;
use std::rc::Rc;

use gpui::{
    AppContext as _, Context, Entity, Hsla, InteractiveElement as _, IntoElement,
    ParentElement as _, Pixels, Render, Styled as _, TestAppContext, UniformListScrollHandle,
    VisualTestContext, Window, div, point, px, uniform_list,
};

const ROW: Pixels = px(20.);
const ROWS: usize = 20;

/// What a row shows: a bar of its own colour.
struct Bar {
    height: Pixels,
    colour: Hsla,
    renders: usize,
}

impl Render for Bar {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        self.renders += 1;
        div()
            .id("bar")
            .w(px(30.))
            .h(self.height)
            .bg(self.colour)
            .child("row")
    }
}

/// A list ten rows high, scaled about its middle when `scale` is set.
struct Host {
    bars: Vec<Entity<Bar>>,
    scroll: UniformListScrollHandle,
    scale: Option<f32>,
    /// Whether the rows have an id, as the sidebar's do.
    named: bool,
    renders: Rc<Cell<usize>>,
}

impl Render for Host {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        self.renders.set(self.renders.get() + 1);
        let bars = self.bars.clone();
        let named = self.named;
        let popup = div().w(px(200.)).h(ROW * 10.).child(
            uniform_list("rows", ROWS, move |range, _, _| {
                range
                    .map(|ix| {
                        let row = div().w_full().child(bars[ix].clone());
                        if named {
                            row.id(("row", ix)).into_any_element()
                        } else {
                            row.into_any_element()
                        }
                    })
                    .collect::<Vec<_>>()
            })
            .track_scroll(&self.scroll)
            .size_full(),
        );
        match self.scale {
            Some(scale) => popup.scale(scale, point(0.5, 0.5)),
            None => popup,
        }
    }
}

struct Rig<'a> {
    host: Entity<Host>,
    bars: Vec<Entity<Bar>>,
    renders: Rc<Cell<usize>>,
    vcx: &'a mut VisualTestContext,
}

/// A colour no other row, nor another `turn` of it, has.
fn colour(ix: usize, turn: usize) -> Hsla {
    gpui::hsla(ix as f32 / ROWS as f32, 1., 0.2 + 0.1 * turn as f32, 1.)
}

fn open(cx: &mut TestAppContext, scale: Option<f32>) -> Rig<'_> {
    let renders = Rc::new(Cell::new(0));
    let counted = renders.clone();
    let (host, vcx) = cx.add_window_view(move |_, cx| Host {
        bars: (0..ROWS)
            .map(|ix| {
                cx.new(|_| Bar {
                    height: ROW,
                    colour: colour(ix, 0),
                    renders: 0,
                })
            })
            .collect(),
        scroll: UniformListScrollHandle::new(),
        scale,
        named: false,
        renders: counted,
    });
    // A list that scrolled may be drawn from a layer, which keeps no rows.
    vcx.update(|w, _| w.set_scroll_layers(false));
    vcx.run_until_parked();
    let bars = host.read_with(vcx, |h, _| h.bars.clone());
    Rig {
        host,
        bars,
        renders,
        vcx,
    }
}

impl Rig<'_> {
    /// Changes the rows `rows` at once and draws one frame.
    fn change(&mut self, rows: &[usize], change: impl Fn(usize, &mut Bar)) {
        let bars = self.bars.clone();
        self.vcx.update(|_, cx| {
            for &ix in rows {
                bars[ix].update(cx, |bar, cx| {
                    change(ix, bar);
                    cx.notify();
                });
            }
        });
        self.vcx.run_until_parked();
    }

    fn drawn(&self, ix: usize) -> usize {
        self.bars[ix].read_with(self.vcx, |b, _| b.renders)
    }

    /// The top of the row's bar in the window, if it is painted.
    fn top(&mut self, ix: usize) -> Option<f32> {
        let ground = self.bars[ix].read_with(self.vcx, |b, _| b.colour);
        self.vcx.update(|w, _| {
            let scale = w.scale_factor();
            let quads = w.painted_quads();
            let bar = quads
                .iter()
                .find(|q| q.background.as_solid() == Some(ground))?;
            Some(bar.bounds.origin.y.0 / scale)
        })
    }

    /// What is painted, in no order: a frame may number its layers otherwise.
    fn painted(&mut self) -> Vec<String> {
        self.vcx.update(|w, _| {
            let mut painted: Vec<_> = w
                .painted_quads()
                .iter()
                .map(|q| {
                    format!(
                        "{:?} {:?} {:?}",
                        q.bounds, q.background, q.content_mask.bounds
                    )
                })
                .chain(w.painted_sprites())
                .collect();
            painted.sort();
            painted
        })
    }

    /// The frame on show is the one drawing everything again gives.
    #[track_caller]
    fn assert_as_drawn_afresh(&mut self) {
        let shown = self.painted();
        assert!(!shown.is_empty());
        self.vcx.update(|w, cx| {
            w.refresh();
            w.draw(cx).clear(cx);
        });
        assert_eq!(shown, self.painted());
    }
}

#[gpui::test]
fn a_row_that_changes_is_drawn_without_its_list(cx: &mut TestAppContext) {
    // The first row is the one the list measures.
    for (ix, named) in [(0, false), (4, false), (0, true), (4, true)] {
        let mut rig = open(cx, None);
        rig.host.update(rig.vcx, |host, cx| {
            host.named = named;
            cx.notify();
        });
        rig.vcx.run_until_parked();
        // Drawn again with nothing changed, the row it measures first must
        // not take over the layout of the one it places.
        rig.host.update(rig.vcx, |_, cx| cx.notify());
        rig.vcx.run_until_parked();
        let host = rig.renders.get();
        let others = rig.drawn(1);
        for turn in 1..=5 {
            let drawn = rig.drawn(ix);
            rig.change(&[ix], |ix, bar| bar.colour = colour(ix, turn));
            assert_eq!(rig.drawn(ix), drawn + 1, "row {ix} is drawn once");
            assert_eq!(rig.top(ix), Some(20. * ix as f32));
        }
        assert_eq!(rig.renders.get(), host, "row {ix}: the list is not drawn");
        assert_eq!(rig.drawn(1), others, "nor is another row");
        rig.assert_as_drawn_afresh();
    }
}

#[gpui::test]
fn two_rows_that_change_at_once_are_drawn_without_their_list(cx: &mut TestAppContext) {
    let mut rig = open(cx, None);
    let host = rig.renders.get();
    for turn in 1..=3 {
        rig.change(&[2, 5], |ix, bar| bar.colour = colour(ix, turn));
        assert_eq!(rig.top(2), Some(40.));
        assert_eq!(rig.top(5), Some(100.));
    }
    // Then one of them alone.
    rig.change(&[5], |ix, bar| bar.colour = colour(ix, 4));
    assert_eq!(rig.renders.get(), host, "the list is not drawn");
    rig.assert_as_drawn_afresh();
}

/// The first row gives every row its height, so the rows below have to move.
#[gpui::test]
fn a_row_that_changes_height_draws_its_list_again(cx: &mut TestAppContext) {
    let mut rig = open(cx, None);
    let host = rig.renders.get();
    rig.change(&[0], |_, bar| bar.height = ROW * 2.);
    assert!(rig.renders.get() > host, "the list is drawn again");
    assert_eq!(rig.top(1), Some(40.), "the rows below moved");
    assert_eq!(rig.top(2), Some(80.));
    rig.assert_as_drawn_afresh();

    // Two rows change, and only one of them its height.
    rig.change(&[0, 2], |ix, bar| {
        bar.colour = colour(ix, 1);
        if ix == 0 {
            bar.height = ROW;
        }
    });
    assert_eq!(rig.top(1), Some(20.));
    assert_eq!(rig.top(2), Some(40.));
    rig.assert_as_drawn_afresh();
}

#[gpui::test]
fn a_list_that_scrolls_in_the_same_frame_is_drawn_again(cx: &mut TestAppContext) {
    let mut rig = open(cx, None);
    for (turn, by) in [(1, 30.), (2, 50.), (3, 0.)] {
        let scroll = rig.host.read_with(rig.vcx, |h, _| h.scroll.clone());
        scroll
            .0
            .borrow()
            .base_handle
            .set_offset(point(px(0.), px(-by)));
        rig.change(&[4], |ix, bar| bar.colour = colour(ix, turn));
        assert_eq!(
            rig.top(4),
            Some(80. - by),
            "the row is where it scrolled to"
        );
        rig.assert_as_drawn_afresh();
    }
}

#[gpui::test]
fn a_row_scrolled_out_while_it_moves_comes_back_as_it_is(cx: &mut TestAppContext) {
    let mut rig = open(cx, None);
    rig.change(&[1], |ix, bar| bar.colour = colour(ix, 1));
    let scroll = rig.host.read_with(rig.vcx, |h, _| h.scroll.clone());
    scroll
        .0
        .borrow()
        .base_handle
        .set_offset(point(px(0.), -ROW * 10.));
    rig.change(&[1], |ix, bar| bar.colour = colour(ix, 2));
    assert_eq!(rig.top(1), None, "it is scrolled out");
    assert_eq!(rig.top(12), Some(40.));

    // It goes on changing out of view, and a row in view changes too.
    rig.change(&[1, 12], |ix, bar| bar.colour = colour(ix, 3));
    assert_eq!(rig.top(1), None);
    assert_eq!(rig.top(12), Some(40.));
    rig.assert_as_drawn_afresh();

    scroll
        .0
        .borrow()
        .base_handle
        .set_offset(point(px(0.), px(0.)));
    rig.host.update(rig.vcx, |_, cx| cx.notify());
    rig.vcx.run_until_parked();
    assert_eq!(rig.top(1), Some(20.), "with its last colour");
    rig.assert_as_drawn_afresh();
}

/// A row in a scaled popup is painted through the popup's scale, which only
/// drawing the popup gives it.
#[gpui::test]
fn a_row_in_a_scaled_popup_draws_its_list_again(cx: &mut TestAppContext) {
    let mut rig = open(cx, Some(0.5));
    // 200 high about its middle, so the first row is at 50 and rows are 10.
    assert_eq!(rig.top(4), Some(90.));
    for turn in 1..=3 {
        let host = rig.renders.get();
        rig.change(&[4], |ix, bar| bar.colour = colour(ix, turn));
        assert!(rig.renders.get() > host, "the popup is drawn again");
        assert_eq!(rig.top(4), Some(90.), "at the popup's scale");
        rig.assert_as_drawn_afresh();
    }

    // At rest it is a list like any other.
    rig.host.update(rig.vcx, |h, cx| {
        h.scale = None;
        cx.notify();
    });
    rig.vcx.run_until_parked();
    let host = rig.renders.get();
    rig.change(&[4], |ix, bar| bar.colour = colour(ix, 4));
    assert_eq!(rig.renders.get(), host, "the list is not drawn");
    assert_eq!(rig.top(4), Some(80.));
}
