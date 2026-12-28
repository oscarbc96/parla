//! A text system that records which font families were laid out, so a test
//! reads the font of a window's text. Like the platforms, it loads some
//! families it does not list ([`HIDDEN`]) and lists some it cannot load
//! ([`UNLOADABLE`]). Names match exactly.

use std::borrow::Cow;
use std::collections::BTreeSet;
use std::sync::{Arc, Mutex};

use gpui::{
    AppContext as _, Bounds, DevicePixels, Font, FontId, FontMetrics, FontRun, GlyphId, LineLayout,
    NoopTextSystem, Pixels, PlatformTextSystem, RenderGlyphParams, Size, TestAppContext,
    TestDispatcher, TextRenderingMode,
};

/// A UI font the tests choose: installed, and not a bundled one.
pub const CHOSEN: &str = "Parla Test Sans";

/// A family that loads but is not listed, as a localized name does.
pub const HIDDEN: &str = "Parla Hidden Sans";
/// A family that is listed but does not load, as a font with no `m` glyph.
pub const UNLOADABLE: &str = "Parla Listed Only";

/// Listed and loadable.
const BOTH: &[&str] = &[
    CHOSEN,
    "Inter",
    "JetBrains Mono",
    "Helvetica",
    ".SystemUIFont",
];

#[derive(Default)]
struct Seen {
    /// Families by [`FontId`].
    ids: Vec<String>,
    drawn: BTreeSet<String>,
}

#[derive(Default)]
pub struct Fonts(Mutex<Seen>);

impl Fonts {
    /// The families of every run of text laid out since [`Fonts::forget`].
    pub fn drawn(&self) -> BTreeSet<String> {
        self.0.lock().unwrap().drawn.clone()
    }

    pub fn forget(&self) {
        self.0.lock().unwrap().drawn.clear();
    }

    /// Fails unless text was drawn in [`CHOSEN`] and none in GPUI's default.
    pub fn assert_chosen(&self) {
        let drawn = self.drawn();
        assert!(drawn.contains(CHOSEN), "{drawn:?}");
        assert!(!drawn.contains(".SystemUIFont"), "{drawn:?}");
    }
}

/// A test app whose text system records into the returned [`Fonts`].
pub fn app() -> (TestAppContext, Arc<Fonts>) {
    let fonts = Arc::new(Fonts::default());
    let cx = TestAppContext::build_with_text_system(TestDispatcher::new(0), None, fonts.clone());
    (cx, fonts)
}

/// Draws every open window.
pub fn draw(cx: &mut TestAppContext) {
    cx.run_until_parked();
    for window in cx.update(|cx| cx.windows()) {
        let _ = cx.update_window(window, |_, window, cx| window.draw(cx).clear(cx));
    }
    cx.run_until_parked();
}

impl PlatformTextSystem for Fonts {
    fn add_fonts(&self, _: Vec<Cow<'static, [u8]>>) -> anyhow::Result<()> {
        Ok(())
    }

    fn all_font_names(&self) -> Vec<String> {
        BOTH.iter()
            .chain([&UNLOADABLE])
            .map(|f| f.to_string())
            .collect()
    }

    fn font_id(&self, font: &Font) -> anyhow::Result<FontId> {
        let family = font.family.to_string();
        anyhow::ensure!(
            BOTH.contains(&family.as_str()) || family == HIDDEN,
            "no font {family}"
        );
        let mut seen = self.0.lock().unwrap();
        let id = seen.ids.iter().position(|f| *f == family);
        Ok(FontId(id.unwrap_or_else(|| {
            seen.ids.push(family);
            seen.ids.len() - 1
        })))
    }

    fn font_metrics(&self, id: FontId) -> FontMetrics {
        NoopTextSystem.font_metrics(id)
    }

    fn typographic_bounds(&self, id: FontId, glyph: GlyphId) -> anyhow::Result<Bounds<f32>> {
        NoopTextSystem.typographic_bounds(id, glyph)
    }

    fn advance(&self, id: FontId, glyph: GlyphId) -> anyhow::Result<Size<f32>> {
        NoopTextSystem.advance(id, glyph)
    }

    fn glyph_for_char(&self, id: FontId, ch: char) -> Option<GlyphId> {
        NoopTextSystem.glyph_for_char(id, ch)
    }

    fn glyph_raster_bounds(
        &self,
        params: &RenderGlyphParams,
    ) -> anyhow::Result<Bounds<DevicePixels>> {
        NoopTextSystem.glyph_raster_bounds(params)
    }

    fn rasterize_glyph(
        &self,
        params: &RenderGlyphParams,
        bounds: Bounds<DevicePixels>,
    ) -> anyhow::Result<(Size<DevicePixels>, Vec<u8>)> {
        NoopTextSystem.rasterize_glyph(params, bounds)
    }

    fn layout_line(&self, text: &str, size: Pixels, runs: &[FontRun]) -> LineLayout {
        let mut seen = self.0.lock().unwrap();
        for run in runs.iter().filter(|r| r.len > 0) {
            if let Some(family) = seen.ids.get(run.font_id.0).cloned() {
                seen.drawn.insert(family);
            }
        }
        drop(seen);
        NoopTextSystem.layout_line(text, size, runs)
    }

    fn recommended_rendering_mode(&self, id: FontId, size: Pixels) -> TextRenderingMode {
        NoopTextSystem.recommended_rendering_mode(id, size)
    }
}
