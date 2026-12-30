//! `InteractiveElement::scale` of the vendored GPUI Fast: what is painted
//! scales about a point, text included, while the layout, the hit area and any
//! clip from outside the element stay where they are.

use std::borrow::Cow;
use std::cell::Cell;
use std::rc::Rc;
use std::sync::Arc;

use gpui::{
    AppContext as _, Bounds, Context, DevicePixels, Entity, Font, FontId, FontMetrics, FontRun,
    GlyphId, Hsla, InteractiveElement as _, IntoElement, LineLayout, Modifiers, MonochromeSprite,
    NoopTextSystem, ParentElement as _, Pixels, PlatformTextSystem, Point, Quad, Render,
    RenderGlyphParams, Result, ScaledPixels, Size, StatefulInteractiveElement as _,
    StyleRefinement, Styled as _, TestAppContext, TestDispatcher, TextRenderingMode,
    VisualTestContext, Window, div, point, px, size,
};

/// The test text system, with glyphs that cover pixels so that they are
/// painted.
struct Glyphs;

impl PlatformTextSystem for Glyphs {
    fn add_fonts(&self, _: Vec<Cow<'static, [u8]>>) -> Result<()> {
        Ok(())
    }

    fn all_font_names(&self) -> Vec<String> {
        NoopTextSystem.all_font_names()
    }

    fn font_id(&self, font: &Font) -> Result<FontId> {
        NoopTextSystem.font_id(font)
    }

    fn font_metrics(&self, id: FontId) -> FontMetrics {
        NoopTextSystem.font_metrics(id)
    }

    fn typographic_bounds(&self, id: FontId, glyph: GlyphId) -> Result<Bounds<f32>> {
        NoopTextSystem.typographic_bounds(id, glyph)
    }

    fn advance(&self, id: FontId, glyph: GlyphId) -> Result<Size<f32>> {
        NoopTextSystem.advance(id, glyph)
    }

    fn glyph_for_char(&self, id: FontId, ch: char) -> Option<GlyphId> {
        NoopTextSystem.glyph_for_char(id, ch)
    }

    fn glyph_raster_bounds(&self, _: &RenderGlyphParams) -> Result<Bounds<DevicePixels>> {
        Ok(Bounds {
            origin: point(DevicePixels(0), DevicePixels(-12)),
            size: size(DevicePixels(10), DevicePixels(12)),
        })
    }

    fn rasterize_glyph(
        &self,
        _: &RenderGlyphParams,
        bounds: Bounds<DevicePixels>,
    ) -> Result<(Size<DevicePixels>, Vec<u8>)> {
        Ok((bounds.size, vec![255; 120]))
    }

    fn layout_line(&self, text: &str, size: Pixels, runs: &[FontRun]) -> LineLayout {
        NoopTextSystem.layout_line(text, size, runs)
    }

    fn recommended_rendering_mode(&self, id: FontId, size: Pixels) -> TextRenderingMode {
        NoopTextSystem.recommended_rendering_mode(id, size)
    }
}

/// The middle of the element.
const MIDDLE: Point<f32> = Point { x: 0.5, y: 0.5 };

/// A view that counts its renders, with a green square in it.
struct Square {
    renders: Rc<Cell<usize>>,
}

impl Render for Square {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        self.renders.set(self.renders.get() + 1);
        div().w(px(20.)).h(px(20.)).bg(gpui::green())
    }
}

/// A red box of 100 by 60 at (40, 40), in a clip of 80 by 200 around it, which
/// cuts 20 px off its right side.
struct Boxed {
    /// `None` never calls `scale`.
    scale: Option<f32>,
    inner: Option<f32>,
    origin: Point<f32>,
    square: Entity<Square>,
    clicks: Rc<Cell<usize>>,
}

impl Render for Boxed {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let clicks = self.clicks.clone();
        let mut text = div().w(px(60.)).h(px(20.)).bg(gpui::blue());
        if let Some(scale) = self.inner {
            text = text.scale(scale, MIDDLE);
        }
        let mut red = div()
            .id("box")
            .debug_selector(|| "box".into())
            .absolute()
            .left(px(0.))
            .top(px(20.))
            .w(px(100.))
            .h(px(60.))
            .bg(gpui::red())
            .border_2()
            .border_color(gpui::black())
            .rounded(px(8.))
            .shadow_md()
            .on_click(move |_, _, _| clicks.set(clicks.get() + 1))
            .child(text.underline().child("ab"))
            .child(
                self.square
                    .clone()
                    .cached(StyleRefinement::default().w(px(20.)).h(px(20.))),
            );
        if let Some(scale) = self.scale {
            red = red.scale(scale, self.origin);
        }
        div()
            .absolute()
            .left(px(40.))
            .top(px(20.))
            .w(px(80.))
            .h(px(200.))
            .overflow_hidden()
            .child(red)
    }
}

/// Holds the box in a view of its own.
struct Page {
    boxed: Entity<Boxed>,
}

impl Render for Page {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div().size_full().child(
            self.boxed
                .clone()
                .cached(StyleRefinement::default().size_full()),
        )
    }
}

struct Rig<'a> {
    page: Entity<Page>,
    boxed: Entity<Boxed>,
    renders: Rc<Cell<usize>>,
    clicks: Rc<Cell<usize>>,
    vcx: &'a mut VisualTestContext,
}

fn app() -> TestAppContext {
    TestAppContext::build_with_text_system(TestDispatcher::new(0), None, Arc::new(Glyphs))
}

fn open(cx: &mut TestAppContext, scale: Option<f32>) -> Rig<'_> {
    let (renders, clicks) = (Rc::new(Cell::new(0)), Rc::new(Cell::new(0)));
    let (r, c) = (renders.clone(), clicks.clone());
    let (page, vcx) = cx.add_window_view(move |_, cx| {
        let square = cx.new(|_| Square { renders: r });
        let boxed = cx.new(|_| Boxed {
            scale,
            inner: None,
            origin: MIDDLE,
            square,
            clicks: c,
        });
        Page { boxed }
    });
    vcx.run_until_parked();
    let boxed = page.read_with(vcx, |p, _| p.boxed.clone());
    Rig {
        page,
        boxed,
        renders,
        clicks,
        vcx,
    }
}

impl Rig<'_> {
    fn set(&mut self, change: impl FnOnce(&mut Boxed)) {
        self.boxed.update(self.vcx, |b, cx| {
            change(b);
            cx.notify();
        });
        self.vcx.run_until_parked();
    }

    /// The first quad painted in `ground`, in device pixels (two to a pixel).
    fn quad(&mut self, ground: Hsla) -> Quad {
        let quads = self.vcx.update(|w, _| w.painted_quads());
        quads
            .into_iter()
            .find(|q| q.background.as_solid() == Some(ground))
            .expect("painted")
    }

    /// The glyphs, wherever their transformation puts them.
    fn glyphs(&mut self) -> Vec<MonochromeSprite> {
        self.vcx
            .update(|w, _| w.painted_scene().monochrome_sprites.clone())
    }
}

fn device(x: f32, y: f32, w: f32, h: f32) -> Bounds<ScaledPixels> {
    Bounds {
        origin: point(ScaledPixels(x), ScaledPixels(y)),
        size: size(ScaledPixels(w), ScaledPixels(h)),
    }
}

/// `b` at half its size about (180, 140), the middle of the box in device
/// pixels.
fn halved(b: Bounds<ScaledPixels>) -> Bounds<ScaledPixels> {
    device(
        b.origin.x.0 / 2. + 90.,
        b.origin.y.0 / 2. + 70.,
        b.size.width.0 / 2.,
        b.size.height.0 / 2.,
    )
}

#[track_caller]
fn assert_near(got: Bounds<ScaledPixels>, want: Bounds<ScaledPixels>, by: f32) {
    let far = |a: ScaledPixels, b: ScaledPixels| (a.0 - b.0).abs() > by;
    assert!(
        !far(got.origin.x, want.origin.x)
            && !far(got.origin.y, want.origin.y)
            && !far(got.size.width, want.size.width)
            && !far(got.size.height, want.size.height),
        "got {got:?}, want {want:?}"
    );
}

/// Everything painted, as text.
fn all(rig: &mut Rig) -> String {
    rig.vcx.update(|w, _| {
        let scene = w.painted_scene();
        format!(
            "{:?} {:?} {:?} {:?}",
            scene.quads, scene.shadows, scene.underlines, scene.monochrome_sprites
        )
    })
}

#[test]
fn a_scale_of_one_paints_what_no_scale_does() {
    let (mut a, mut b, mut c) = (app(), app(), app());
    let plain = all(&mut open(&mut a, None));
    assert_eq!(all(&mut open(&mut b, Some(1.))), plain);
    assert_eq!(all(&mut open(&mut c, Some(f32::NAN))), plain);
}

#[test]
fn the_box_its_border_shadow_and_text_scale_about_its_middle() {
    let mut cx = app();
    let mut rig = open(&mut cx, None);
    let shadow = |rig: &mut Rig| rig.vcx.update(|w, _| w.painted_scene().shadows[0]);
    let line = |rig: &mut Rig| rig.vcx.update(|w, _| w.painted_underlines()[0]);
    assert_near(
        rig.quad(gpui::red()).bounds,
        device(80., 80., 200., 120.),
        0.,
    );
    let (shadow_was, line_was, glyphs_were) = (shadow(&mut rig), line(&mut rig), rig.glyphs());
    assert_eq!(glyphs_were.len(), 2);

    rig.set(|b| b.scale = Some(0.5));
    let red = rig.quad(gpui::red());
    assert_near(red.bounds, device(130., 110., 100., 60.), 0.01);
    assert_eq!(red.corner_radii.top_left, ScaledPixels(8.));
    // The border is a quad of its own, over what the box holds.
    let quads = rig.vcx.update(|w, _| w.painted_quads());
    let border = quads.iter().find(|q| q.border_widths.top.0 > 0.);
    let border = border.expect("a border");
    assert_eq!(border.border_widths.top, ScaledPixels(2.));
    assert_eq!(border.bounds, red.bounds);
    let now = shadow(&mut rig);
    assert_near(now.bounds, halved(shadow_was.bounds), 0.01);
    assert_eq!(now.blur_radius.0, shadow_was.blur_radius.0 / 2.);
    let now = line(&mut rig);
    assert_eq!(now.bounds.size.width.0, line_was.bounds.size.width.0 / 2.);
    assert!(now.bounds.size.height.0 >= 1., "a hairline still shows");

    let glyphs = rig.glyphs();
    assert_eq!(glyphs.len(), 2);
    for (glyph, was) in glyphs.iter().zip(&glyphs_were) {
        assert_eq!((glyph.bounds, &glyph.tile), (was.bounds, &was.tile));
        let m = glyph.transformation;
        assert_eq!(m.rotation_scale, [[0.5, 0.], [0., 0.5]]);
        assert_eq!(m.translation, [90., 70.]);
    }
}

#[test]
fn the_origin_stays_put() {
    let mut cx = app();
    let mut rig = open(&mut cx, Some(0.5));
    rig.set(|b| b.origin = point(0.5, 0.));
    assert_near(
        rig.quad(gpui::red()).bounds,
        device(130., 80., 100., 60.),
        0.01,
    );
    rig.set(|b| b.origin = point(1., 0.5));
    assert_near(
        rig.quad(gpui::red()).bounds,
        device(180., 110., 100., 60.),
        0.01,
    );
}

/// The clip ends at 120 px; the box ends at 140 at rest and past it at any
/// scale here.
#[test]
fn a_clip_from_outside_does_not_move() {
    let mut cx = app();
    let mut rig = open(&mut cx, None);
    // A box with round corners may be painted in pieces, each with its mask.
    let right = |rig: &mut Rig, ground: Hsla| {
        rig.vcx
            .update(|w, _| w.painted_quads())
            .iter()
            .filter(|q| q.background.as_solid() == Some(ground))
            .map(|q| q.content_mask.bounds.origin.x.0 + q.content_mask.bounds.size.width.0)
            .fold(0., f32::max)
    };
    for scale in [None, Some(0.9), Some(0.5), Some(1.5)] {
        rig.set(|b| b.scale = scale);
        let at = right(&mut rig, gpui::red());
        assert!((at - 240.).abs() < 1., "{scale:?}: clipped at {at}");
        let at = right(&mut rig, gpui::blue());
        assert!((at - 240.).abs() < 1., "{scale:?}: a child clipped at {at}");
    }
}

#[test]
fn scales_inside_each_other_multiply() {
    let mut cx = app();
    let mut rig = open(&mut cx, Some(0.5));
    let once = rig.quad(gpui::blue()).bounds;
    assert_near(
        device(0., 0., 60., 20.),
        device(0., 0., once.size.width.0, once.size.height.0),
        0.01,
    );
    rig.set(|b| b.inner = Some(0.5));
    let twice = rig.quad(gpui::blue()).bounds;
    let want = device(once.origin.x.0 + 15., once.origin.y.0 + 5., 30., 10.);
    assert_near(twice, want, 0.01);
}

/// The hit area is the laid out one from the first frame of a motion.
#[test]
fn a_click_lands_where_the_element_is_laid_out() {
    let mut cx = app();
    let rig = open(&mut cx, Some(0.5));
    let laid_out = rig.vcx.debug_bounds("box").expect("box");
    assert_eq!(laid_out.size, size(px(100.), px(60.)));
    let corner = laid_out.origin + point(px(10.), px(10.));
    rig.vcx.simulate_click(corner, Modifiers::none());
    assert_eq!(rig.clicks.get(), 1);
}

/// A view in a scaled element is drawn afresh, and one around it is replayed
/// as it was painted.
#[test]
fn a_kept_view_is_never_left_at_a_scale_nor_scaled_twice() {
    let mut cx = app();
    let mut rig = open(&mut cx, Some(1.));
    let full = rig.quad(gpui::green()).bounds;
    assert_near(
        device(0., 0., 40., 40.),
        device(0., 0., full.size.width.0, full.size.height.0),
        0.,
    );
    let drawn = rig.renders.get();
    rig.set(|_| {});
    assert_eq!(rig.renders.get(), drawn, "at rest the view is kept");

    rig.set(|b| b.scale = Some(0.5));
    assert_near(rig.quad(gpui::green()).bounds, halved(full), 0.01);
    let scaled = rig.quad(gpui::red()).bounds;
    let drawn = rig.renders.get();
    rig.page.update(rig.vcx, |_, cx| cx.notify());
    rig.vcx.run_until_parked();
    assert_eq!(rig.renders.get(), drawn, "the view around it is replayed");
    assert_eq!(rig.quad(gpui::red()).bounds, scaled);
    assert_near(rig.quad(gpui::green()).bounds, halved(full), 0.01);

    rig.set(|b| b.scale = Some(1.));
    assert_eq!(rig.quad(gpui::green()).bounds, full);
    let drawn = rig.renders.get();
    rig.set(|_| {});
    assert_eq!(rig.renders.get(), drawn, "and kept again");
}

/// A button of Parla, pressed.
struct Pressable;

impl Render for Pressable {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        use themes::ActiveTheme as _;
        let colors = *cx.theme().colors();
        div().size_full().items_start().child(
            components::controls::button(
                "press",
                "Go",
                components::controls::ButtonKind::Primary,
                true,
                &colors,
            )
            .debug_selector(|| "press".into()),
        )
    }
}

/// The label of a pressed button shrinks with its fill.
#[test]
fn a_pressed_buttons_label_scales_with_it() {
    let mut cx = app();
    cx.update(|cx| {
        themes::init_default(cx);
        components::init(cx);
    });
    let (_, vcx) = cx.add_window_view(|_, _| Pressable);
    vcx.run_until_parked();
    let at = vcx.debug_bounds("press").expect("button").center();
    let scales = |vcx: &mut VisualTestContext| {
        vcx.update(|w, cx| {
            w.refresh();
            w.draw(cx).clear(cx);
            w.painted_scene()
                .monochrome_sprites
                .iter()
                .map(|s| s.transformation.rotation_scale[0][0])
                .collect::<Vec<_>>()
        })
    };
    assert_eq!(scales(vcx), [1.0, 1.0]);
    vcx.simulate_mouse_down(at, gpui::MouseButton::Left, Modifiers::none());
    scales(vcx);
    vcx.executor()
        .advance_clock(std::time::Duration::from_millis(121));
    vcx.run_until_parked();
    let pressed = scales(vcx);
    assert!(
        pressed.len() == 2 && pressed.iter().all(|s| (s - 0.97).abs() < 0.002),
        "{pressed:?}"
    );
}
