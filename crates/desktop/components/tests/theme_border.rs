//! A view draws the border width the theme file sets.

use std::io::Cursor;
use std::sync::Arc;

use ::media::{ImageCache, MediaError, MediaFetcher};
use components::attachment_strip::tile;
use components::controls::check_box;
use components::files::Card;
use components::timeline_dividers::render_new;
use domain::ImageRef;
use futures::future::{BoxFuture, ready};
use gpui::{
    Context, InteractiveElement as _, IntoElement, ParentElement as _, Render, Styled as _,
    TestAppContext, VisualTestContext, Window, div,
};
use image::{ImageFormat, Rgba, RgbaImage};
use themes::ActiveTheme as _;
use themes::metrics::{LAYOUT_ATTACHMENT_TILE_HEIGHT, LAYOUT_ATTACHMENT_TILE_WIDTH};

use crate::common;

struct Unticked;

impl Render for Unticked {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let colors = *cx.theme().colors();
        div().flex().flex_col().items_start().size_full().child(
            check_box("box", false, &colors, colors.border).debug_selector(|| "box".to_string()),
        )
    }
}

/// The top border width, in logical px, drawn at `box`.
fn border(cx: &mut VisualTestContext) -> f32 {
    cx.update(|window, cx| window.draw(cx).clear(cx));
    let b = cx.debug_bounds("box").expect("check box drawn");
    let (scale, quads) = cx.update(|w, _| (w.scale_factor(), w.painted_quads()));
    let near = |a: f32, b: gpui::Pixels| (a - b.as_f32() * scale).abs() < 1.0;
    quads
        .iter()
        .filter(|q| {
            near(q.bounds.origin.x.0, b.origin.x)
                && near(q.bounds.origin.y.0, b.origin.y)
                && near(q.bounds.size.width.0, b.size.width)
        })
        .map(|q| q.border_widths.top.0 / scale)
        .reduce(f32::max)
        .expect("the box's quad")
}

#[gpui::test]
fn a_check_box_has_the_hairline_of_the_theme(cx: &mut TestAppContext) {
    cx.update(|cx| {
        themes::init_default(cx);
        components::init(cx);
    });
    let (_view, vcx) = cx.add_window_view(|_, _| Unticked);
    assert_eq!(border(vcx), 1.0, "an absent key keeps the default");
    vcx.update(|_, cx| common::apply_theme(cx, r#""border.width.hairline": 2"#));
    assert_eq!(border(vcx), 2.0);
    vcx.update(|_, cx| common::apply_theme(cx, r#""radius.sm": 6"#));
    assert_eq!(border(vcx), 1.0, "an absent key keeps the default");
}

struct Png;

impl MediaFetcher for Png {
    fn fetch(&self, _: &ImageRef, _: u64) -> BoxFuture<'static, Result<Vec<u8>, MediaError>> {
        let img = RgbaImage::from_pixel(400, 400, Rgba([20, 120, 200, 255]));
        let mut out = Cursor::new(Vec::new());
        img.write_to(&mut out, ImageFormat::Png).unwrap();
        Box::pin(ready(Ok(out.into_inner())))
    }
}

struct Tile;

impl Render for Tile {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let card = Card::Image {
            src: ImageRef::Web("https://example.invalid/a.png".into()),
            name: "a.png".into(),
            size: 1,
        };
        div()
            .w(LAYOUT_ATTACHMENT_TILE_WIDTH)
            .h(LAYOUT_ATTACHMENT_TILE_HEIGHT)
            .child(tile(&card, cx.theme(), &common::en(), "tile", true))
    }
}

/// The size the tile's picture is drawn with.
fn picture(cx: &mut VisualTestContext) -> (f32, f32) {
    for _ in 0..3 {
        cx.run_until_parked();
        cx.update(|window, cx| window.draw(cx).clear(cx));
    }
    let b = cx.debug_bounds("media-picture").expect("picture drawn");
    (b.size.width.as_f32(), b.size.height.as_f32())
}

#[gpui::test]
fn an_attachment_picture_fits_inside_the_themed_hairline(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().expect("temp dir");
    cx.update(|cx| {
        themes::init_default(cx);
        components::init(cx);
        cx.set_global(ImageCache::new(
            Arc::new(Png),
            dir.path().to_path_buf(),
            8 << 20,
        ));
    });
    let (_view, vcx) = cx.add_window_view(|_, _| Tile);
    let (width, height) = (
        LAYOUT_ATTACHMENT_TILE_WIDTH.as_f32(),
        LAYOUT_ATTACHMENT_TILE_HEIGHT.as_f32(),
    );
    assert_eq!(picture(vcx), (width - 2.0, height - 2.0));
    vcx.update(|_, cx| common::apply_theme(cx, r#""border.width.hairline": 2"#));
    assert_eq!(picture(vcx), (width - 4.0, height - 4.0));
}

struct NewDivider;

impl Render for NewDivider {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .size_full()
            .child(render_new(&common::en(), cx.theme()))
    }
}

/// The height of the rule drawn in the "New" divider, in logical px.
fn rule(cx: &mut VisualTestContext) -> f32 {
    cx.update(|window, cx| window.draw(cx).clear(cx));
    let b = cx
        .debug_bounds("timeline-new-divider")
        .expect("divider drawn");
    let (scale, quads) = cx.update(|w, _| (w.scale_factor(), w.painted_quads()));
    let (top, bottom) = (b.top().as_f32() * scale, b.bottom().as_f32() * scale);
    quads
        .iter()
        .filter(|q| q.bounds.origin.y.0 > top && q.bounds.origin.y.0 < bottom)
        .map(|q| q.bounds.size.height.0 / scale)
        .reduce(f32::max)
        .expect("the rule's quad")
}

#[gpui::test]
fn a_filled_rule_has_the_hairline_of_the_theme(cx: &mut TestAppContext) {
    cx.update(|cx| {
        themes::init_default(cx);
        components::init(cx);
    });
    let (_view, vcx) = cx.add_window_view(|_, _| NewDivider);
    assert_eq!(rule(vcx), 1.0, "an absent key keeps the default");
    vcx.update(|_, cx| common::apply_theme(cx, r#""border.width.hairline": 2"#));
    assert_eq!(rule(vcx), 2.0);
}
