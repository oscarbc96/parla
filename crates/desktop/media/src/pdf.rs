//! PDF pages through `hayro`, a pure-Rust rasteriser: nothing in a PDF runs
//! (scripts are never read) and nothing is fetched. A page is drawn on demand,
//! at most [`PDF_PAGE_MAX_PIXELS`], and drawn pages are held in a
//! [`PageCache`] with a byte budget. Positions are in page points, from the
//! top left of the page.

use std::ops::Range;
use std::sync::Arc;

use gpui::RenderImage;
use hayro::hayro_interpret::font::{Glyph, GlyphRun};
use hayro::hayro_interpret::hayro_cmap::BfString;
use hayro::hayro_interpret::hayro_syntax::Pdf;
use hayro::hayro_interpret::hayro_syntax::object::dict::keys::{A, ANNOTS, RECT, S, SUBTYPE, URI};
use hayro::hayro_interpret::hayro_syntax::object::{Array, Dict, Name, String as PdfString};
use hayro::hayro_interpret::hayro_syntax::page::Page;
use hayro::hayro_interpret::{
    BlendMode, ClipPath, Context, Device, DrawMode, DrawProps, Image, ImageDrawProps,
    InterpreterCache, InterpreterSettings, RectExt as _, SoftMask, TransformExt as _,
    interpret_page,
};
use hayro::kurbo::{Affine, BezPath, Rect as KRect};
use hayro::vello_cpu::color::palette::css::WHITE;
use hayro::{PixmapSettings, RenderCache, RenderSettings};
use image::{Frame, RgbaImage};

/// Largest PDF opened (50 MB).
pub const PDF_MAX_BYTES: u64 = 50 * 1024 * 1024;
/// Most pages shown; a longer document is cut here.
pub const PDF_MAX_PAGES: usize = 2000;
/// Most pixels of one drawn page (32 MB as BGRA).
pub const PDF_PAGE_MAX_PIXELS: u64 = 8_000_000;
/// Longest side of one drawn page.
const PDF_PAGE_MAX_SIDE: f32 = 8192.0;
/// Bytes of drawn pages a viewer keeps.
pub const PDF_CACHE_BYTES: usize = 96 * 1024 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PdfError {
    /// Not a PDF, or one without pages.
    Invalid,
    /// It asks for a password.
    Encrypted,
}

/// A rectangle in page points, from the top left.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PdfRect {
    pub x0: f32,
    pub y0: f32,
    pub x1: f32,
    pub y1: f32,
}

impl PdfRect {
    pub fn contains(&self, x: f32, y: f32) -> bool {
        x >= self.x0 && x <= self.x1 && y >= self.y0 && y <= self.y1
    }

    fn from_kurbo(r: KRect) -> Self {
        Self {
            x0: r.x0 as f32,
            y0: r.y0 as f32,
            x1: r.x1 as f32,
            y1: r.y1 as f32,
        }
    }
}

/// One glyph's text and box, in the order the page draws them.
#[derive(Debug, Clone, PartialEq)]
pub struct PdfGlyph {
    pub rect: PdfRect,
    pub text: String,
}

/// A web or mail link on a page.
#[derive(Debug, Clone, PartialEq)]
pub struct PdfLink {
    pub rect: PdfRect,
    pub url: String,
}

/// A point on a page.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PdfPoint {
    pub page: usize,
    pub x: f32,
    pub y: f32,
}

impl PdfPoint {
    /// Before the first glyph of the first page.
    pub const START: PdfPoint = PdfPoint {
        page: 0,
        x: f32::NEG_INFINITY,
        y: f32::NEG_INFINITY,
    };

    /// After the last glyph of `page`.
    pub fn end_of(page: usize) -> PdfPoint {
        PdfPoint {
            page,
            x: f32::INFINITY,
            y: f32::INFINITY,
        }
    }
}

/// An open PDF. Cheap to share with background threads; each call reads the
/// page afresh, so nothing grows with the pages visited.
#[derive(Clone)]
pub struct PdfDoc {
    pdf: Arc<Pdf>,
    sizes: Arc<[(f32, f32)]>,
}

impl PdfDoc {
    pub fn open(bytes: Vec<u8>) -> Result<Self, PdfError> {
        use hayro::hayro_interpret::hayro_syntax::LoadPdfError;
        let pdf = Pdf::new(bytes).map_err(|e| match e {
            LoadPdfError::Decryption(_) => PdfError::Encrypted,
            LoadPdfError::Invalid => PdfError::Invalid,
        })?;
        let sizes: Arc<[(f32, f32)]> = pdf
            .pages()
            .iter()
            .take(PDF_MAX_PAGES)
            .map(|p| p.render_dimensions())
            .collect();
        if sizes.is_empty() {
            return Err(PdfError::Invalid);
        }
        Ok(Self {
            pdf: Arc::new(pdf),
            sizes,
        })
    }

    pub fn page_count(&self) -> usize {
        self.sizes.len()
    }

    /// Width and height of page `i` in points.
    pub fn page_size(&self, i: usize) -> (f32, f32) {
        self.sizes.get(i).copied().unwrap_or((1.0, 1.0))
    }

    pub fn page_sizes(&self) -> &[(f32, f32)] {
        &self.sizes
    }

    fn page(&self, i: usize) -> Option<&Page<'_>> {
        (i < self.sizes.len()).then(|| &self.pdf.pages()[i])
    }

    /// Page `i` on white at `scale` device pixels per point (less when that
    /// would pass the pixel caps), as BGRA.
    pub fn render(&self, i: usize, scale: f32) -> Option<Arc<RenderImage>> {
        let page = self.page(i)?;
        let (w, h) = page.render_dimensions();
        let cap = (PDF_PAGE_MAX_PIXELS as f32 / (w * h)).sqrt();
        let scale = scale
            .min(cap)
            .min(PDF_PAGE_MAX_SIDE / w.max(h))
            .max(1.0 / w.min(h));
        let pixmap = hayro::render(
            page,
            &RenderCache::new(),
            &InterpreterSettings::default(),
            &RenderSettings::default(),
            &PixmapSettings {
                x_scale: scale,
                y_scale: scale,
                bg_color: WHITE,
            },
        );
        let mut bgra = pixmap.data_as_u8_slice().to_vec();
        for p in bgra.as_chunks_mut::<4>().0 {
            p.swap(0, 2);
        }
        let img = RgbaImage::from_raw(pixmap.width().into(), pixmap.height().into(), bgra)?;
        Some(Arc::new(RenderImage::new(vec![Frame::new(img)])))
    }

    /// The text of page `i`.
    pub fn text(&self, i: usize) -> Vec<PdfGlyph> {
        let Some(page) = self.page(i) else {
            return Vec::new();
        };
        let (w, h) = page.render_dimensions();
        let cache = InterpreterCache::new();
        let mut context = Context::new(
            page.initial_transform(true).to_kurbo(),
            KRect::new(0.0, 0.0, w.into(), h.into()),
            &cache,
            page.xref(),
            InterpreterSettings::default(),
        );
        let mut text = TextDevice(Vec::new());
        interpret_page(page, &mut context, &mut text);
        text.0
    }

    /// The links of page `i` that may open in a browser.
    pub fn links(&self, i: usize) -> Vec<PdfLink> {
        let Some(page) = self.page(i) else {
            return Vec::new();
        };
        let Some(annots) = page.raw().get::<Array<'_>>(ANNOTS) else {
            return Vec::new();
        };
        let to_page: Affine = page.initial_transform(true).to_kurbo();
        annots
            .iter::<Dict<'_>>()
            .filter_map(|a| {
                if a.get::<Name<'_>>(SUBTYPE)?.as_ref() != b"Link" {
                    return None;
                }
                let action = a.get::<Dict<'_>>(A)?;
                if action.get::<Name<'_>>(S)?.as_ref() != b"URI" {
                    return None;
                }
                let url = action.get::<PdfString<'_>>(URI)?;
                let url = std::str::from_utf8(url.as_bytes()).ok()?;
                let ok = ["https://", "http://", "mailto:"]
                    .iter()
                    .any(|p| url.starts_with(p));
                if !ok || url.chars().any(char::is_control) {
                    return None;
                }
                let rect = a.get::<hayro::hayro_interpret::hayro_syntax::object::Rect>(RECT)?;
                let rect = to_page.transform_rect_bbox(rect.to_kurbo());
                Some(PdfLink {
                    rect: PdfRect::from_kurbo(rect),
                    url: url.to_owned(),
                })
            })
            .collect()
    }
}

/// Collects glyphs; draws nothing.
struct TextDevice(Vec<PdfGlyph>);

impl<'a> Device<'a> for TextDevice {
    fn draw_path(&mut self, _: &BezPath, _: DrawProps<'a>, _: &DrawMode) {}
    fn push_clip_path(&mut self, _: &ClipPath) {}
    fn push_transparency_group(
        &mut self,
        _: f32,
        _: Option<SoftMask<'a>>,
        _: BlendMode,
        _: bool,
        _: bool,
    ) {
    }
    fn draw_image(&mut self, _: Image<'a, '_>, _: ImageDrawProps<'a>) {}
    fn pop_clip(&mut self) {}
    fn pop_transparency_group(&mut self) {}

    fn draw_glyph_run(&mut self, run: &GlyphRun<'_, 'a>, props: DrawProps<'a>, _: &DrawMode) {
        for g in run.glyphs() {
            let text = match g.as_unicode() {
                Some(BfString::Char(c)) => c.to_string(),
                Some(BfString::String(s)) => s,
                None => continue,
            };
            let advance = match &**g {
                Glyph::Outline(o) => o.advance_width(),
                Glyph::Type3(t) => t.advance_width(),
            };
            // Glyph space is 1000 units to the em, baseline at zero.
            let local = KRect::new(0.0, -200.0, advance.unwrap_or(500.0).into(), 800.0);
            let rect = (props.transform * g.transform()).transform_rect_bbox(local);
            self.0.push(PdfGlyph {
                rect: PdfRect::from_kurbo(rect),
                text,
            });
        }
    }
}

/// The glyph of `glyphs` nearest `(x, y)`: lines count before columns.
fn nearest(glyphs: &[PdfGlyph], x: f32, y: f32) -> Option<usize> {
    let gap = |v: f32, a: f32, b: f32| (a - v).max(v - b).max(0.0);
    let mid = |g: &PdfGlyph| (g.rect.x0 + g.rect.x1) / 2.0;
    glyphs
        .iter()
        .enumerate()
        .min_by(|(_, a), (_, b)| {
            let key = |g: &PdfGlyph| {
                (
                    gap(y, g.rect.y0, g.rect.y1),
                    gap(x, g.rect.x0, g.rect.x1),
                    (x - mid(g)).abs(),
                )
            };
            let (a, b) = (key(a), key(b));
            a.0.total_cmp(&b.0)
                .then(a.1.total_cmp(&b.1))
                .then(a.2.total_cmp(&b.2))
        })
        .map(|(i, _)| i)
}

/// The glyphs of `page` selected between `a` and `b`.
pub fn selection_range(glyphs: &[PdfGlyph], page: usize, a: PdfPoint, b: PdfPoint) -> Range<usize> {
    let (from, to) = if a.page <= b.page { (a, b) } else { (b, a) };
    if page < from.page || page > to.page || glyphs.is_empty() {
        return 0..0;
    }
    let at = |p: PdfPoint| match p.y {
        y if y == f32::NEG_INFINITY => 0,
        y if y == f32::INFINITY => glyphs.len() - 1,
        _ => nearest(glyphs, p.x, p.y).unwrap_or(0),
    };
    let start = (page == from.page).then(|| at(from));
    let end = (page == to.page).then(|| at(to));
    match (start, end) {
        (Some(s), Some(e)) => s.min(e)..s.max(e) + 1,
        (Some(s), None) => s..glyphs.len(),
        (None, Some(e)) => 0..e + 1,
        (None, None) => 0..glyphs.len(),
    }
}

/// The text between `a` and `b`, with a line break where the page starts a
/// new line.
pub fn selected_text(text: impl Fn(usize) -> Vec<PdfGlyph>, a: PdfPoint, b: PdfPoint) -> String {
    let mut out = String::new();
    for page in a.page.min(b.page)..=a.page.max(b.page) {
        let glyphs = text(page);
        let mut last: Option<PdfRect> = None;
        if !out.is_empty() {
            out.push('\n');
        }
        for g in &glyphs[selection_range(&glyphs, page, a, b)] {
            if let Some(l) = last {
                let middle = (g.rect.y0 + g.rect.y1) / 2.0;
                if middle < l.y0 || middle > l.y1 {
                    out.push('\n');
                } else if g.rect.x0 - l.x1 > (l.y1 - l.y0) * 0.25
                    && !out.ends_with(' ')
                    && g.text != " "
                {
                    out.push(' ');
                }
            }
            out.push_str(&g.text);
            last = Some(g.rect);
        }
    }
    out
}

/// Where each page sits in one column, at `scale` pixels per point with `gap`
/// pixels before each page.
#[derive(Debug, Clone)]
pub struct PdfLayout {
    tops: Vec<f32>,
    sizes: Vec<(f32, f32)>,
    height: f32,
    width: f32,
}

impl PdfLayout {
    pub fn new(sizes: &[(f32, f32)], scale: f32, gap: f32) -> Self {
        let mut y = 0.0;
        let mut width = 0.0f32;
        let mut tops = Vec::with_capacity(sizes.len());
        let sizes: Vec<_> = sizes
            .iter()
            .map(|(w, h)| {
                let (w, h) = (w * scale, h * scale);
                tops.push(y + gap);
                y += gap + h;
                width = width.max(w);
                (w, h)
            })
            .collect();
        Self {
            tops,
            sizes,
            height: y + gap,
            width,
        }
    }

    pub fn height(&self) -> f32 {
        self.height
    }

    /// Width of the widest page.
    pub fn width(&self) -> f32 {
        self.width
    }

    pub fn page_top(&self, i: usize) -> f32 {
        self.tops.get(i).copied().unwrap_or(0.0)
    }

    pub fn page_size(&self, i: usize) -> (f32, f32) {
        self.sizes.get(i).copied().unwrap_or((0.0, 0.0))
    }

    fn bottom(&self, i: usize) -> f32 {
        self.tops[i] + self.sizes[i].1
    }

    /// The pages any part of which is between `top` and `top + view`.
    pub fn visible(&self, top: f32, view: f32) -> Range<usize> {
        let mut first = self.tops.partition_point(|&t| t <= top).saturating_sub(1);
        if first < self.tops.len() && self.bottom(first) <= top {
            first += 1;
        }
        let end = self.tops.partition_point(|&t| t < top + view);
        first.min(end)..end
    }

    /// The page at the middle of the view.
    pub fn current(&self, top: f32, view: f32) -> usize {
        let middle = top + view / 2.0;
        self.tops
            .partition_point(|&t| t <= middle)
            .saturating_sub(1)
    }
}

/// Drawn pages, least recently used first, within a byte budget.
pub struct PageCache {
    budget: usize,
    bytes: usize,
    pages: Vec<((usize, u32), Arc<RenderImage>)>,
}

fn image_bytes(i: &RenderImage) -> usize {
    let s = i.size(0);
    s.width.0 as usize * s.height.0 as usize * 4
}

impl PageCache {
    pub fn new(budget: usize) -> Self {
        Self {
            budget,
            bytes: 0,
            pages: Vec::new(),
        }
    }

    pub fn bytes(&self) -> usize {
        self.bytes
    }

    pub fn get(&self, page: usize, scale: f32) -> Option<Arc<RenderImage>> {
        let key = (page, scale.to_bits());
        self.pages
            .iter()
            .find(|(k, _)| *k == key)
            .map(|(_, i)| i.clone())
    }

    /// Any picture of `page`: what to show while the right size is drawn.
    pub fn any(&self, page: usize) -> Option<Arc<RenderImage>> {
        self.pages
            .iter()
            .rev()
            .find(|((p, _), _)| *p == page)
            .map(|(_, i)| i.clone())
    }

    /// Marks `page` as used now.
    pub fn touch(&mut self, page: usize, scale: f32) {
        let key = (page, scale.to_bits());
        if let Some(i) = self.pages.iter().position(|(k, _)| *k == key) {
            let e = self.pages.remove(i);
            self.pages.push(e);
        }
    }

    /// Adds a picture and returns those dropped, for their textures to be
    /// released. The new one is always kept.
    pub fn insert(
        &mut self,
        page: usize,
        scale: f32,
        image: Arc<RenderImage>,
    ) -> Vec<Arc<RenderImage>> {
        self.bytes += image_bytes(&image);
        self.pages.push(((page, scale.to_bits()), image));
        let mut dropped = Vec::new();
        while self.bytes > self.budget && self.pages.len() > 1 {
            let (_, old) = self.pages.remove(0);
            self.bytes -= image_bytes(&old);
            dropped.push(old);
        }
        dropped
    }

    /// Empties the cache, returning what it held.
    pub fn clear(&mut self) -> Vec<Arc<RenderImage>> {
        self.bytes = 0;
        self.pages.drain(..).map(|(_, i)| i).collect()
    }
}
