//! Shapes, paints and hit-tests the text of a [`TextInput`]: selection, caret, underlined
//! marked text, placeholder, and the mouse handlers.

use std::ops::Range;
use std::rc::Rc;

use gpui::{
    AnyElement, App, AvailableSpace, Bounds, ContentMask, CursorStyle, Element, ElementId,
    ElementInputHandler, Entity, GlobalElementId, Hitbox, HitboxBehavior, InspectorElementId,
    IntoElement, LayoutId, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, Pixels,
    Point, ScrollEvent, SharedString, Size, Style, TextAlign, TextRun, UnderlineStyle, Window,
    WrappedLine, fill, point, px, relative, size,
};
use themes::ActiveTheme;
use unicode_segmentation::UnicodeSegmentation;

use super::TextInput;
use super::scroll::ScrollState;
use media::MediaImage;

use crate::live_format::StyleKind;
use crate::rich_text::RichColors;

/// The shaped hard lines and their shared geometry. Byte offsets stay relative to `text`.
struct Shaped {
    text: SharedString,
    lines: Vec<WrappedLine>,
    line_height: Pixels,
    /// The first visual row of each code block, in order: a strip one row high
    /// sits above it for the block's language label.
    strips: Vec<usize>,
}

struct Row<'a> {
    line: &'a WrappedLine,
    line_start: usize,
    row: usize,
    start: usize,
    end: usize,
    index: usize,
}

impl Shaped {
    fn shape(
        window: &Window,
        text: SharedString,
        font_size: Pixels,
        runs: &[TextRun],
        wrap_width: Option<Pixels>,
        line_height: Pixels,
        blocks: &[usize],
    ) -> gpui::Result<Self> {
        let lines =
            window
                .text_system()
                .shape_text(text.clone(), font_size, runs, wrap_width, None)?;
        let lines: Vec<WrappedLine> = lines.into_iter().collect();
        let mut strips = Vec::with_capacity(blocks.len());
        if !blocks.is_empty() {
            let (mut start, mut row) = (0, 0);
            for line in &lines {
                if blocks.contains(&start) {
                    strips.push(row);
                }
                start += line.len() + 1;
                row += line.wrap_boundaries().len() + 1;
            }
        }
        Ok(Self {
            text,
            lines,
            line_height,
            strips,
        })
    }

    /// The height of the strip above the line whose first visual row is `row`.
    fn strip(&self, row: usize) -> Pixels {
        if self.strips.binary_search(&row).is_ok() {
            self.line_height
        } else {
            px(0.0)
        }
    }

    fn size(&self) -> Size<Pixels> {
        let mut width = px(0.0);
        let mut height = self.line_height * self.strips.len() as f32;
        for line in &self.lines {
            let size = line.size(self.line_height);
            width = width.max(size.width);
            height += size.height;
        }
        size(width, height)
    }

    fn line_count(&self) -> usize {
        self.lines
            .iter()
            .map(|line| line.wrap_boundaries().len() + 1)
            .sum()
    }

    fn wrap_byte(line: &WrappedLine, wrap: usize) -> usize {
        let boundary = line.wrap_boundaries()[wrap];
        line.runs()[boundary.run_ix].glyphs[boundary.glyph_ix].index
    }

    fn row(line: &WrappedLine, line_start: usize, row: usize, index: usize) -> Row<'_> {
        let row_start = if row == 0 {
            0
        } else {
            Self::wrap_byte(line, row - 1)
        };
        let row_end = if row < line.wrap_boundaries().len() {
            Self::wrap_byte(line, row)
        } else {
            line.len()
        };
        Row {
            line,
            line_start,
            row,
            start: line_start + row_start,
            end: line_start + row_end,
            index,
        }
    }

    fn row_at(&self, target: usize) -> Option<Row<'_>> {
        let mut line_start = 0;
        let mut first_row = 0;
        for line in &self.lines {
            let rows = line.wrap_boundaries().len() + 1;
            if target < first_row + rows {
                return Some(Self::row(line, line_start, target - first_row, target));
            }
            first_row += rows;
            line_start += line.len() + 1;
        }
        None
    }

    /// The row holding `index`. A byte at a soft-wrap boundary belongs to the
    /// row after it, unless the caret has `upstream` affinity (End on the
    /// row before), which keeps it at that row's end.
    fn row_for_index(&self, index: usize, upstream: bool) -> Option<Row<'_>> {
        let mut line_start = 0;
        let mut first_row = 0;
        for line in &self.lines {
            let line_end = line_start + line.len();
            if index <= line_end {
                let within = index.saturating_sub(line_start);
                let row = line
                    .wrap_boundaries()
                    .iter()
                    .enumerate()
                    .take_while(|(wrap, _)| {
                        let at = Self::wrap_byte(line, *wrap);
                        at < within || (at == within && !upstream)
                    })
                    .count();
                return Some(Self::row(line, line_start, row, first_row + row));
            }
            first_row += line.wrap_boundaries().len() + 1;
            line_start = line_end + 1;
        }
        None
    }

    fn closest_byte_index_for_pixel_point(&self, p: Point<Pixels>) -> Result<usize, usize> {
        if p.y < px(0.0) {
            return Err(0);
        }
        let mut line_y = px(0.0);
        let mut line_start = 0;
        let mut first_row = 0;
        for line in &self.lines {
            line_y += self.strip(first_row);
            first_row += line.wrap_boundaries().len() + 1;
            let line_height = line.size(self.line_height).height;
            if p.y < line_y + line_height {
                // A point in the block's strip belongs to its first row.
                let within = point(p.x, (p.y - line_y).max(px(0.0)));
                return match line.closest_index_for_position(within, self.line_height) {
                    Ok(i) => Ok(line_start + i),
                    Err(i) => Err(line_start + i),
                };
            }
            line_y += line_height;
            line_start += line.len() + 1;
        }
        Err(self.text.len())
    }

    fn selection_from_pixel_point(&self, p: Point<Pixels>) -> Range<usize> {
        let index = match self.closest_byte_index_for_pixel_point(p) {
            Ok(i) | Err(i) => i,
        };
        self.text
            .split_word_bound_indices()
            .find(|(start, word)| {
                let end = *start + word.len();
                index >= *start && index < end || index == self.text.len() && end == self.text.len()
            })
            .map_or(index..index, |(start, word)| start..start + word.len())
    }

    fn visual_position_for_byte_index(
        &self,
        index: usize,
        upstream: bool,
    ) -> Option<Point<Pixels>> {
        if index > self.text.len() {
            return None;
        }
        let row = self.row_for_index(index, upstream)?;
        let within = index - row.line_start;
        let row_start = row.start - row.line_start;
        let x = row.line.unwrapped_layout.x_for_index(within)
            - row.line.unwrapped_layout.x_for_index(row_start);
        Some(point(x, self.row_y(row.index)))
    }

    fn row_y(&self, row: usize) -> Pixels {
        let strips = self.strips.partition_point(|first| *first <= row);
        self.line_height * (row + strips) as f32
    }

    /// The start or end of the row holding `at`, and whether the caret there
    /// has upstream affinity: the end of a row that soft-wraps into the next.
    fn row_edge(&self, at: usize, end: bool, upstream: bool) -> (usize, bool) {
        self.row_for_index(at, upstream).map_or((at, false), |row| {
            if end {
                (row.end, row.row < row.line.wrap_boundaries().len())
            } else {
                (row.start, false)
            }
        })
    }

    fn vertical(
        &self,
        at: usize,
        down: bool,
        x: Option<Pixels>,
        upstream: bool,
    ) -> (usize, Option<Pixels>, bool) {
        let Some(current) = self.row_for_index(at, upstream) else {
            return (at, x, upstream);
        };
        let target = if down {
            current.index.checked_add(1)
        } else {
            current.index.checked_sub(1)
        };
        let Some(target) = target.and_then(|index| self.row_at(index)) else {
            return (at, x, upstream);
        };
        let x = x.or_else(|| {
            self.visual_position_for_byte_index(at, upstream)
                .map(|p| p.x)
        });
        let Some(x) = x else {
            return (at, None, upstream);
        };
        let within = point(x, self.line_height * (target.row as f32 + 0.5));
        let index = match target
            .line
            .closest_index_for_position(within, self.line_height)
        {
            Ok(i) | Err(i) => target.line_start + i,
        };
        // Past the right edge of a row that wraps on, the caret stays on it.
        let upstream = index == target.end && target.row < target.line.wrap_boundaries().len();
        (index, Some(x), upstream)
    }

    fn selection_bounds(&self, range: Range<usize>) -> Vec<Bounds<Pixels>> {
        if range.is_empty() {
            return Vec::new();
        }
        let mut result = Vec::new();
        let mut line_start = 0;
        let mut first_row = 0;
        for line in &self.lines {
            let mut row_start = 0;
            for row in 0..=line.wrap_boundaries().len() {
                let row_end = if row < line.wrap_boundaries().len() {
                    Self::wrap_byte(line, row)
                } else {
                    line.len()
                };
                let start = range.start.max(line_start + row_start);
                let end = range.end.min(line_start + row_end);
                if start < end {
                    let base_x = line.unwrapped_layout.x_for_index(row_start);
                    let x0 = line.unwrapped_layout.x_for_index(start - line_start) - base_x;
                    let x1 = line.unwrapped_layout.x_for_index(end - line_start) - base_x;
                    let (left, right) = if x0 <= x1 { (x0, x1) } else { (x1, x0) };
                    result.push(Bounds::new(
                        point(left, self.row_y(first_row)),
                        size(right - left, self.line_height),
                    ));
                }
                first_row += 1;
                row_start = row_end;
            }
            line_start += line.len() + 1;
        }
        result
    }

    fn paint(
        &self,
        origin: Point<Pixels>,
        bounds: Bounds<Pixels>,
        window: &mut Window,
        cx: &mut App,
    ) -> gpui::Result<()> {
        let mut origin = origin;
        let mut first_row = 0;
        for line in &self.lines {
            origin.y += self.strip(first_row);
            first_row += line.wrap_boundaries().len() + 1;
            line.paint(
                origin,
                self.line_height,
                TextAlign::Left,
                Some(bounds),
                window,
                cx,
            )?;
            origin.y += line.size(self.line_height).height;
        }
        Ok(())
    }
}

/// What the last paint laid out, kept for hit testing and caret moves.
pub struct Laid {
    shaped: Shaped,
    /// How the real text maps onto the painted text (bullets, replaced spans).
    display: Display,
    /// Where the text's top-left sits in the window (scroll applied).
    pub origin: Point<Pixels>,
    pub line_height: Pixels,
}

/// What a masked input shows for each character.
const BULLET: char = '\u{2022}';

/// What a replaced span shows: one glyph, painted transparently under its image.
const PLACEHOLDER: char = 'W';

/// The text a masked input paints for `real`: one bullet per character.
fn mask_text(real: &str) -> String {
    real.chars().map(|_| BULLET).collect()
}

/// How the real text maps onto the painted text: bullets for a masked input,
/// one placeholder glyph per span the image resolver knows.
struct Display {
    /// The text the input holds, whatever it paints.
    real: SharedString,
    /// The text painted: `real`, its bullets, or placeholders in place of spans.
    text: SharedString,
    masked: bool,
    /// Spans painted as their image instead of their text, in real order.
    replaced: Vec<Replaced>,
}

struct Replaced {
    real: Range<usize>,
    /// The placeholder glyph's byte range in the painted text.
    disp: Range<usize>,
    image: domain::ImageRef,
    alt: SharedString,
}

impl Display {
    fn new(i: &TextInput, cx: &App) -> Self {
        let real = SharedString::from(i.text().to_string());
        if i.masked {
            let text = SharedString::from(mask_text(&real));
            return Self {
                real,
                text,
                masked: true,
                replaced: Vec::new(),
            };
        }
        // Nothing to replace: the painted text is the real text.
        if i.spans().is_empty() || !i.has_span_images() || !media::has_image_cache(cx) {
            return Self {
                text: real.clone(),
                real,
                masked: false,
                replaced: Vec::new(),
            };
        }
        let mut text = String::with_capacity(real.len());
        let mut replaced = Vec::new();
        let mut last = 0;
        for span in i.spans() {
            let (start, end) = (span.range.start, span.range.end);
            if start < last
                || start >= end
                || end > real.len()
                || !real.is_char_boundary(start)
                || !real.is_char_boundary(end)
            {
                continue;
            }
            let Some(image) = i.span_image(&span.inline, cx) else {
                continue;
            };
            text.push_str(&real[last..start]);
            let disp_start = text.len();
            text.push(PLACEHOLDER);
            replaced.push(Replaced {
                real: span.range.clone(),
                disp: disp_start..disp_start + PLACEHOLDER.len_utf8(),
                image,
                alt: SharedString::from(real[start..end].to_string()),
            });
            last = end;
        }
        text.push_str(&real[last..]);
        Self {
            real,
            text: SharedString::from(text),
            masked: false,
            replaced,
        }
    }

    /// Whether the span at `real` is painted as an image.
    fn is_replaced(&self, real: &Range<usize>) -> bool {
        self.replaced.iter().any(|r| r.real == *real)
    }

    /// The painted ranges painted transparently, under their images.
    fn hidden(&self) -> impl Iterator<Item = Range<usize>> + '_ {
        self.replaced.iter().map(|r| r.disp.clone())
    }

    /// Real byte offset to the painted text's offset.
    fn disp(&self, i: usize) -> usize {
        if self.masked {
            let mut i = i.min(self.real.len());
            while !self.real.is_char_boundary(i) {
                i -= 1;
            }
            return self.real[..i].chars().count() * BULLET.len_utf8();
        }
        let mut d = i;
        for r in &self.replaced {
            if i <= r.real.start {
                break;
            }
            // Inside a span, both edges collapse to its placeholder.
            if i < r.real.end {
                return r.disp.start;
            }
            d -= (r.real.end - r.real.start) - r.disp.len();
        }
        d
    }

    /// The painted text's offset to a real byte offset. A click inside a
    /// placeholder lands on the nearer edge of its span.
    fn real_at(&self, d: usize) -> usize {
        if self.masked {
            return self
                .real
                .char_indices()
                .nth(d / BULLET.len_utf8())
                .map_or(self.real.len(), |(b, _)| b);
        }
        let mut real = d;
        for r in &self.replaced {
            if d < r.disp.start {
                break;
            }
            if d < r.disp.end {
                let left = d - r.disp.start;
                let right = r.disp.end - d;
                return if left < right {
                    r.real.start
                } else {
                    r.real.end
                };
            }
            real += (r.real.end - r.real.start) - r.disp.len();
        }
        real.min(self.real.len())
    }
}

impl Laid {
    /// The ground of the code block holding `r`: air round the glyphs, more at the
    /// edge of the text, less where a line of other text sits right against it.
    fn code_rect(&self, r: Range<usize>, width: Pixels) -> Option<Bounds<Pixels>> {
        let block = self.block_rect(r.clone(), width)?;
        let above = if r.start > 0 {
            themes::metrics::SPACE_1
        } else {
            themes::metrics::SPACE_2
        };
        let below = if r.end < self.shaped.text.len() {
            themes::metrics::SPACE_1
        } else {
            themes::metrics::SPACE_2
        };
        let side = themes::metrics::SPACE_2;
        let strip = self
            .shaped
            .row_for_index(r.start, false)
            .map_or(px(0.0), |row| self.shaped.strip(row.index));
        Some(Bounds::new(
            point(block.origin.x - side, block.origin.y - above - strip),
            size(
                block.size.width + side * 2.0,
                block.size.height + strip + above + below,
            ),
        ))
    }

    /// Whether this layout was made for `text`.
    pub fn matches(&self, text: &str) -> bool {
        self.display.real.as_ref() == text
    }

    fn local(&self, p: Point<Pixels>) -> Point<Pixels> {
        p - self.origin
    }

    pub fn index_at(&self, p: Point<Pixels>) -> usize {
        match self
            .shaped
            .closest_byte_index_for_pixel_point(self.local(p))
        {
            Ok(i) | Err(i) => self.display.real_at(i),
        }
    }

    pub fn word_at(&self, p: Point<Pixels>) -> Range<usize> {
        if self.display.masked {
            // A masked value gives no word boundaries away.
            return 0..self.display.real.len();
        }
        let r = self.shaped.selection_from_pixel_point(self.local(p));
        self.display.real_at(r.start)..self.display.real_at(r.end)
    }

    /// Visual rows in the layout.
    pub fn rows(&self) -> usize {
        self.shaped.line_count()
    }

    /// Start or end of the visual row holding `at`.
    pub fn row_edge(&self, at: usize, end: bool, upstream: bool) -> (usize, bool) {
        let (index, upstream) = self.shaped.row_edge(self.display.disp(at), end, upstream);
        (self.display.real_at(index), upstream)
    }

    /// The visual row holding the caret at `at`.
    pub fn row_of(&self, at: usize, upstream: bool) -> Option<usize> {
        self.shaped
            .row_for_index(self.display.disp(at), upstream)
            .map(|row| row.index)
    }

    /// One visual row up or down, keeping the horizontal target.
    pub fn vertical(
        &self,
        at: usize,
        down: bool,
        x: Option<Pixels>,
        upstream: bool,
    ) -> (usize, Option<Pixels>, bool) {
        let (index, x, upstream) = self
            .shaped
            .vertical(self.display.disp(at), down, x, upstream);
        (self.display.real_at(index), x, upstream)
    }

    /// Window bounds of the text in `r` (a caret-wide box for an empty range).
    pub fn bounds_of(&self, r: Range<usize>) -> Option<Bounds<Pixels>> {
        if r.is_empty() {
            return self.caret(r.start, false);
        }
        let rects = self
            .shaped
            .selection_bounds(self.display.disp(r.start)..self.display.disp(r.end));
        let (first, rest) = rects.split_first().map(|(f, r)| (*f, r))?;
        let mut b = first;
        for q in rest {
            b = b.union(q);
        }
        Some(Bounds::new(self.origin + b.origin, b.size))
    }

    fn caret(&self, at: usize, upstream: bool) -> Option<Bounds<Pixels>> {
        let p = self
            .shaped
            .visual_position_for_byte_index(self.display.disp(at), upstream)?;
        Some(Bounds::new(
            self.origin + p,
            size(themes::metrics::LAYOUT_CARET, self.line_height),
        ))
    }
}

/// What a painted range looks like under live formatting.
#[derive(Clone, Copy, PartialEq)]
enum Look {
    Style(StyleKind),
    /// A mention or group: painted as a pill.
    Mention,
    /// A token of a code block.
    Syntax(crate::snippet_highlight::Class),
}

/// A look over a range of the painted text.
struct LookRange {
    range: Range<usize>,
    look: Look,
}

/// The live-format painting of one frame: the looks (painted offsets) and what they
/// are drawn with. Empty looks when live formatting is off or nothing is styled.
struct Format {
    looks: Vec<LookRange>,
    /// Each code block: its start in the text, its painted range and its language.
    blocks: Vec<(usize, Range<usize>, &'static crate::snippet::Language)>,
    colors: RichColors,
    code_font: SharedString,
}

/// The looks and text runs of the last frame. The looks are rebuilt only when the text,
/// spans or styles (the buffer revision), the painted spans or the theme change, and the
/// runs only when those or their own inputs change, so an unchanged frame builds neither.
#[derive(Default)]
pub(super) struct FormatCache {
    looks: Option<LooksKey>,
    format: Option<Rc<Format>>,
    runs: Option<(RunsKey, Rc<Vec<TextRun>>)>,
    pub(super) builds: usize,
}

struct LooksKey {
    rev: u64,
    replaced: Vec<Range<usize>>,
    /// The theme the colours were taken from (a new theme is a new `Arc`).
    theme: std::sync::Arc<themes::Theme>,
    code_font: SharedString,
}

impl FormatCache {
    /// Whether the code font the looks were built with is no longer the setting.
    pub(super) fn code_font_changed(&self, cx: &App) -> bool {
        self.looks
            .as_ref()
            .is_some_and(|k| k.code_font.as_ref() != crate::live_settings::code_font_str(cx))
    }
}

struct RunsKey {
    format: Option<*const Format>,
    len: usize,
    color: gpui::Hsla,
    font: gpui::Font,
    hidden: Vec<Range<usize>>,
}

impl Format {
    /// The looks of this frame, from the cache when nothing they depend on changed.
    fn cached(i: &TextInput, display: &Display, cx: &App) -> Option<Rc<Format>> {
        if !i.live_format || i.masked {
            return None;
        }
        let theme = cx.theme();
        let font_now = crate::live_settings::code_font_str(cx);
        let mut cache = i.format_cache.borrow_mut();
        // An unchanged frame compares a theme pointer and a font name: nothing is built.
        let fresh = cache.looks.as_ref().is_some_and(|k| {
            k.rev == i.buf.revision()
                && std::sync::Arc::ptr_eq(&k.theme, theme)
                && k.code_font.as_ref() == font_now
                && display
                    .replaced
                    .iter()
                    .map(|r| &r.real)
                    .eq(k.replaced.iter())
        });
        if !fresh {
            let code_font = SharedString::from(font_now.to_string());
            cache.builds += 1;
            cache.format =
                Format::new(i, display, RichColors::from_theme(theme), code_font.clone())
                    .map(Rc::new);
            cache.looks = Some(LooksKey {
                rev: i.buf.revision(),
                replaced: display.replaced.iter().map(|r| r.real.clone()).collect(),
                theme: theme.clone(),
                code_font,
            });
            cache.runs = None;
        }
        cache.format.clone()
    }

    fn new(
        i: &TextInput,
        display: &Display,
        colors: RichColors,
        code_font: SharedString,
    ) -> Option<Self> {
        let mut looks = Vec::new();
        for sp in i.styles().iter() {
            let r = display.disp(sp.range.start)..display.disp(sp.range.end);
            if !r.is_empty() || sp.kind.is_block() {
                looks.push(LookRange {
                    range: r,
                    look: Look::Style(sp.kind),
                });
            }
        }
        for sp in i.spans() {
            let mention = matches!(
                sp.inline,
                domain::Inline::User { .. }
                    | domain::Inline::Conversation { .. }
                    | domain::Inline::Group { .. }
                    | domain::Inline::Broadcast(_)
            );
            if mention && !display.is_replaced(&sp.range) {
                looks.push(LookRange {
                    range: display.disp(sp.range.start)..display.disp(sp.range.end),
                    look: Look::Mention,
                });
            }
        }
        // After the block's own look, so a token's colour wins.
        let mut blocks = Vec::new();
        for r in i.styles().ranges(StyleKind::CodeBlock) {
            let block = &i.text()[r.clone()];
            let language = match i.styles().language(r.start) {
                Some(id) => crate::snippet::fence_language(id),
                None => Some(crate::snippet::detect_language(block)),
            };
            let Some(language) = language else { continue };
            blocks.push((
                r.start,
                display.disp(r.start)..display.disp(r.end),
                language,
            ));
            let mut at = r.start;
            for line in block.split('\n').take(crate::snippet::MAX_LINES) {
                for (s, class) in crate::snippet_highlight::highlight(language, line) {
                    looks.push(LookRange {
                        range: display.disp(at + s.start)..display.disp(at + s.end),
                        look: Look::Syntax(class),
                    });
                }
                at += line.len() + 1;
            }
        }
        if looks.is_empty() {
            return None;
        }
        Some(Self {
            looks,
            blocks,
            colors,
            code_font,
        })
    }

    /// Where the looks change the text runs (their edges).
    fn cuts(&self, len: usize, cuts: &mut Vec<usize>) {
        for l in &self.looks {
            if !l.range.is_empty() {
                cuts.extend([l.range.start.min(len), l.range.end.min(len)]);
            }
        }
    }

    /// Dresses the run over `a..b`: weight, slant, lines, the code font, colours.
    fn dress(&self, run: &mut TextRun, a: usize, b: usize) {
        let c = &self.colors;
        let (mut code, mut mention) = (false, false);
        for l in self
            .looks
            .iter()
            .filter(|l| l.range.start <= a && b <= l.range.end)
        {
            match l.look {
                Look::Style(StyleKind::Bold) => run.font.weight = themes::metrics::FONT_WEIGHT_BOLD,
                Look::Style(StyleKind::Italic) => run.font.style = gpui::FontStyle::Italic,
                Look::Style(StyleKind::Underline) => {
                    run.underline = Some(UnderlineStyle {
                        thickness: px(1.0),
                        color: None,
                        wavy: false,
                    });
                }
                Look::Style(StyleKind::Strike) => {
                    run.strikethrough = Some(gpui::StrikethroughStyle {
                        thickness: px(1.0),
                        color: None,
                    });
                }
                Look::Style(StyleKind::Code) => {
                    code = true;
                    run.color = c.code_text;
                }
                Look::Style(StyleKind::CodeBlock) => code = true,
                Look::Style(StyleKind::Quote) => run.color = c.muted,
                Look::Mention => mention = true,
                Look::Syntax(class) => run.color = crate::rich_text::class_color(class, c),
            }
        }
        if code {
            run.font.family = self.code_font.clone();
        }
        if mention {
            run.color = c.mention_text;
            if run.font.weight < themes::metrics::FONT_WEIGHT_SEMIBOLD {
                run.font.weight = themes::metrics::FONT_WEIGHT_SEMIBOLD;
            }
        }
    }
}

/// A filled (and maybe outlined) rounded rect painted under the text.
struct Deco {
    rect: Bounds<Pixels>,
    bg: gpui::Hsla,
    border: Option<gpui::Hsla>,
    radius: Pixels,
}

impl Format {
    /// The rects under the text: code and mention pills per row, code blocks over the full width and a
    /// little beyond it, and the quote bars (a bar sits in the margin left of its lines).
    fn decos(&self, laid: &Laid, width: Pixels) -> (Vec<Deco>, Vec<(Bounds<Pixels>, gpui::Hsla)>) {
        let c = &self.colors;
        let (mut decos, mut bars) = (Vec::new(), Vec::new());
        for l in &self.looks {
            match l.look {
                Look::Style(StyleKind::Code) | Look::Mention => {
                    // The chip is a ground only: no border, as in a sent message.
                    let bg = if l.look == Look::Mention {
                        c.mention_bg
                    } else {
                        c.code_bg
                    };
                    for b in laid.shaped.selection_bounds(l.range.clone()) {
                        let rect = crate::chip::pill(Bounds::new(laid.origin + b.origin, b.size));
                        decos.push(Deco {
                            rect,
                            bg,
                            border: None,
                            radius: crate::chip::pill_radius(rect),
                        });
                    }
                }
                Look::Style(StyleKind::CodeBlock) => {
                    if let Some(rect) = laid.code_rect(l.range.clone(), width) {
                        decos.push(Deco {
                            rect,
                            bg: c.code_bg,
                            border: Some(c.code_border),
                            radius: themes::metrics::RADIUS_MD,
                        });
                    }
                }
                Look::Style(StyleKind::Quote) => {
                    if let Some(r) = laid.block_rect(l.range.clone(), width) {
                        // 2px, like a sent quote's rule, a gap of 8px before the text.
                        let bar = themes::metrics::SPACE_1;
                        bars.push((
                            Bounds::new(
                                point(r.origin.x - themes::metrics::SPACE_4 - bar, r.origin.y),
                                size(bar, r.size.height),
                            ),
                            c.border,
                        ));
                    }
                }
                _ => {}
            }
        }
        (decos, bars)
    }
}

impl Laid {
    /// The window rect of the rows holding `r` (painted offsets of the lines), across
    /// `width`; an empty range is its one row.
    fn block_rect(&self, r: Range<usize>, width: Pixels) -> Option<Bounds<Pixels>> {
        let first = self.shaped.visual_position_for_byte_index(r.start, false)?;
        let last = self.shaped.visual_position_for_byte_index(r.end, true)?;
        Some(Bounds::new(
            self.origin + point(px(0.0), first.y),
            size(width, last.y - first.y + self.line_height),
        ))
    }
}

/// Where each code block starts in the painted text.
fn block_starts(format: Option<&Format>) -> Vec<usize> {
    format.map_or_else(Vec::new, |f| {
        f.blocks.iter().map(|(_, range, _)| range.start).collect()
    })
}

pub struct TextElement {
    input: Entity<TextInput>,
    max_rows: f32,
    /// The caret view paints a blinking caret; otherwise this paints it solid.
    blinking: bool,
}

impl TextElement {
    pub fn new(input: Entity<TextInput>, max_rows: f32, blinking: bool) -> Self {
        Self {
            input,
            max_rows,
            blinking,
        }
    }

    /// The input's token in painted offsets, with its style; none when masked.
    fn token_disp(i: &TextInput, display: &Display) -> Option<(Range<usize>, super::InputToken)> {
        let t = i.token.as_ref().filter(|_| !i.masked)?;
        let end = t.range.end.min(i.buf.text().len());
        (t.range.start < end).then(|| (display.disp(t.range.start)..display.disp(end), t.clone()))
    }

    /// [`Self::runs`] from the cache when the frame has no composition or token and the
    /// looks, text length, colour, font and hidden ranges are the last frame's.
    #[allow(clippy::too_many_arguments)]
    fn runs_cached(
        cache: &std::cell::RefCell<FormatCache>,
        window: &Window,
        len: usize,
        marked: Option<Range<usize>>,
        color: gpui::Hsla,
        hidden: &[Range<usize>],
        token: Option<&(Range<usize>, super::InputToken)>,
        format: Option<&Format>,
    ) -> Rc<Vec<TextRun>> {
        if marked.is_some() || token.is_some() {
            return Rc::new(Self::runs(
                window, len, marked, color, hidden, token, format,
            ));
        }
        let format_ptr = format.map(|f| f as *const Format);
        let font = window.text_style().font();
        let mut c = cache.borrow_mut();
        // Compared in place: an unchanged frame copies nothing.
        if let Some((k, runs)) = &c.runs
            && k.format == format_ptr
            && k.len == len
            && k.color == color
            && k.font == font
            && k.hidden == hidden
        {
            return runs.clone();
        }
        let runs = Rc::new(Self::runs(window, len, None, color, hidden, None, format));
        let key = RunsKey {
            format: format_ptr,
            len,
            color,
            font,
            hidden: hidden.to_vec(),
        };
        c.runs = Some((key, runs.clone()));
        runs
    }

    fn runs(
        window: &Window,
        len: usize,
        marked: Option<Range<usize>>,
        color: gpui::Hsla,
        hidden: &[Range<usize>],
        token: Option<&(Range<usize>, super::InputToken)>,
        format: Option<&Format>,
    ) -> Vec<TextRun> {
        let font = window.text_style().font();
        let plain = |a: usize, b: usize| {
            let mut run = TextRun {
                len: b - a,
                font: font.clone(),
                color,
                background_color: None,
                underline: None,
                strikethrough: None,
            };
            if let Some(f) = format {
                f.dress(&mut run, a, b);
            }
            run
        };
        // Every boundary where a run's look changes: the composition's edges
        // and the placeholders painted under an image.
        let mut cuts = vec![0, len];
        if let Some(m) = &marked {
            cuts.extend([m.start.min(len), m.end.min(len)]);
        }
        for r in hidden {
            cuts.extend([r.start.min(len), r.end.min(len)]);
        }
        if let Some((r, _)) = token {
            cuts.extend([r.start.min(len), r.end.min(len)]);
        }
        if let Some(f) = format {
            f.cuts(len, &mut cuts);
        }
        cuts.sort_unstable();
        cuts.dedup();
        cuts.retain(|c| *c <= len);
        let mut v = Vec::new();
        for pair in cuts.windows(2) {
            let (a, b) = (pair[0], pair[1]);
            if a >= b {
                continue;
            }
            let transparent = hidden.iter().any(|r| r.start <= a && b <= r.end);
            let underlined = marked.as_ref().is_some_and(|m| m.start <= a && b <= m.end);
            let tok = token.filter(|(r, _)| r.start <= a && b <= r.end);
            if let Some((_, t)) = tok
                && !transparent
                && !underlined
            {
                v.push(TextRun {
                    font: gpui::Font {
                        family: t.font_family.clone(),
                        ..font.clone()
                    },
                    color: t.color,
                    ..plain(a, b)
                });
            } else if transparent {
                v.push(TextRun {
                    color: color.opacity(0.0),
                    ..plain(a, b)
                });
            } else if underlined {
                v.push(TextRun {
                    underline: Some(UnderlineStyle {
                        thickness: px(1.0),
                        color: Some(color),
                        wavy: false,
                    }),
                    ..plain(a, b)
                });
            } else {
                v.push(plain(a, b));
            }
        }
        v
    }

    /// Lays out and prepaints each code block's language label, in its strip.
    fn labels(
        &self,
        format: &Format,
        laid: &Laid,
        bounds: Bounds<Pixels>,
        window: &mut Window,
        cx: &mut App,
    ) -> Vec<AnyElement> {
        let (open, list) = {
            let input = self.input.read(cx);
            (input.code_menu, input.code_menu_focus.clone())
        };
        let mut labels = Vec::with_capacity(format.blocks.len());
        for (start, range, language) in &format.blocks {
            let Some(rect) = laid.code_rect(range.clone(), bounds.size.width) else {
                continue;
            };
            let mut label = super::code_label::code_label(
                &self.input,
                *start,
                language,
                list.as_ref().filter(|_| open == Some(*start)),
                cx,
            );
            let min = size(AvailableSpace::MinContent, AvailableSpace::MinContent);
            let drawn = label.layout_as_root(min, window, cx);
            let origin = point(
                rect.right() - drawn.width - themes::metrics::SPACE_1,
                rect.top() + px(1.0),
            );
            window.with_content_mask(
                Some(ContentMask {
                    bounds: reach(bounds),
                }),
                |window| label.prepaint_at(origin, window, cx),
            );
            labels.push(label);
        }
        labels
    }

    /// Lays out and prepaints the custom emoji images over their placeholders:
    /// a square, centred on the line and on the placeholder glyph.
    fn images(
        laid: &Laid,
        font_size: Pixels,
        window: &mut Window,
        cx: &mut App,
    ) -> Vec<AnyElement> {
        let side = laid.line_height.min(font_size * 1.25);
        let mut images = Vec::with_capacity(laid.display.replaced.len());
        for r in &laid.display.replaced {
            let Some(rect) = laid
                .shaped
                .selection_bounds(r.disp.clone())
                .into_iter()
                .next()
            else {
                continue;
            };
            let rect = Bounds::new(laid.origin + rect.origin, rect.size);
            let origin = point(
                rect.origin.x + (rect.size.width - side) * 0.5,
                rect.origin.y + (rect.size.height - side) * 0.5,
            );
            let box_size = size(side, side);
            let mut image = MediaImage::new(r.image.clone(), r.alt.to_string())
                .max_size(side.as_f32(), side.as_f32())
                .fixed()
                .into_any_element();
            image.layout_as_root(box_size.map(AvailableSpace::Definite), window, cx);
            image.prepaint_at(origin, window, cx);
            images.push(image);
        }
        images
    }
}

/// `bounds` with the composer's inset, which bars and code blocks reach into.
fn reach(bounds: Bounds<Pixels>) -> Bounds<Pixels> {
    let (mx, my) = (themes::metrics::SPACE_5, themes::metrics::SPACE_2);
    Bounds::new(
        bounds.origin - point(mx, my),
        size(bounds.size.width + mx * 2.0, bounds.size.height + my * 2.0),
    )
}

pub struct Prepaint {
    laid: Option<Laid>,
    hitbox: Hitbox,
    selection: Vec<Bounds<Pixels>>,
    /// A solid caret, when the caret view is not blinking it.
    caret: Option<Bounds<Pixels>>,
    /// Custom emoji painted over their placeholders.
    images: Vec<AnyElement>,
    /// The token's rounded fill, per row.
    token: Vec<(Bounds<Pixels>, gpui::Hsla)>,
    /// Live formatting: chips and code blocks under the text, quote bars in the margin.
    decos: Vec<Deco>,
    bars: Vec<(Bounds<Pixels>, gpui::Hsla)>,
    /// The language labels of the code blocks, over their top right corner.
    labels: Vec<AnyElement>,
}

impl Element for TextElement {
    type RequestLayoutState = ();
    type PrepaintState = Prepaint;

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
        let (text, placeholder, hidden, token, format) = {
            let i = self.input.read(cx);
            let display = Display::new(i, cx);
            let hidden: Vec<_> = display.hidden().collect();
            let token = Self::token_disp(i, &display);
            let format = Format::cached(i, &display, cx);
            (display.text, i.placeholder.clone(), hidden, token, format)
        };
        let empty = text.is_empty();
        let shown = if empty { placeholder } else { text };
        let font_size = window.text_style().font_size.to_pixels(window.rem_size());
        let line_height = window.line_height();
        let max_h = line_height * self.max_rows;
        let color = window.text_style().color;
        let token = token.filter(|_| !empty);
        let runs = Self::runs_cached(
            &self.input.read(cx).format_cache,
            window,
            shown.len(),
            None,
            color,
            &hidden,
            token.as_ref(),
            format.as_deref().filter(|_| !empty),
        );
        let mut style = Style::default();
        style.size.width = relative(1.0).into();
        let blocks = block_starts(format.as_deref());
        let id = window.request_measured_layout(style, move |known, available, window, _| {
            let width = known.width.or(match available.width {
                gpui::AvailableSpace::Definite(w) => Some(w),
                _ => None,
            });
            let h = if shown.is_empty() {
                line_height * (1 + blocks.len()) as f32
            } else {
                Shaped::shape(
                    window,
                    shown.clone(),
                    font_size,
                    &runs,
                    width,
                    line_height,
                    &blocks,
                )
                .map(|s| s.size().height.max(line_height))
                .unwrap_or(line_height)
            };
            Size {
                width: width.unwrap_or_default(),
                height: h.min(max_h),
            }
        });
        (id, ())
    }

    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) -> Prepaint {
        let colors = cx.theme().colors();
        let (focus, caret_slot) = {
            let i = self.input.read(cx);
            (i.focus.clone(), i.caret_slot.clone())
        };
        let (
            display,
            placeholder,
            placeholder_color,
            marked,
            mut sel,
            scroll,
            upstream,
            token,
            format,
        ) = {
            let i = self.input.read(cx);
            let display = Display::new(i, cx);
            let token = Self::token_disp(i, &display);
            let format = Format::cached(i, &display, cx);
            (
                display,
                i.placeholder.clone(),
                i.placeholder_color,
                i.buf.marked(),
                i.buf.selection(),
                i.scroll.get().y,
                i.caret_upstream(),
                token,
                format,
            )
        };
        let hidden: Vec<_> = display.hidden().collect();
        let style = window.text_style();
        let font_size = style.font_size.to_pixels(window.rem_size());
        let line_height = window.line_height();
        let empty = display.text.is_empty();
        let (shown, color) = if empty {
            (placeholder, placeholder_color.unwrap_or(colors.text_muted))
        } else {
            (display.text.clone(), style.color)
        };
        let marked = marked.map(|m| display.disp(m.start)..display.disp(m.end));
        let token = token.filter(|_| !empty);
        let runs = Self::runs_cached(
            &self.input.read(cx).format_cache,
            window,
            shown.len(),
            marked,
            color,
            &hidden,
            token.as_ref(),
            format.as_deref().filter(|_| !empty),
        );
        // A shaping failure (for example a font load error) paints nothing
        // rather than panicking the app.
        let Ok(shaped) = Shaped::shape(
            window,
            shown,
            font_size,
            &runs,
            Some(bounds.size.width),
            line_height,
            &block_starts(format.as_deref()),
        ) else {
            caret_slot.place(None, cx);
            return Prepaint {
                laid: None,
                hitbox: window.insert_hitbox(bounds, HitboxBehavior::Normal),
                selection: Vec::new(),
                caret: None,
                images: Vec::new(),
                token: Vec::new(),
                decos: Vec::new(),
                bars: Vec::new(),
                labels: Vec::new(),
            };
        };
        let content_h = shaped.size().height;
        let max_y = (content_h - bounds.size.height).max(px(0.0));
        let mut scroll_y = scroll.clamp(px(0.0), max_y);
        let mut laid = Laid {
            shaped,
            display,
            origin: bounds.origin,
            line_height,
        };
        let (follow, drag) = {
            let i = self.input.read(cx);
            let follow = (i.buf.selection_generation(), i.rev, upstream, bounds.size);
            (
                (i.followed != Some(follow)).then_some(follow),
                i.drag.filter(|_| i.selecting && max_y > px(0.0)),
            )
        };
        // Keep the caret in view when it moved, the text changed or the box
        // did; otherwise the wheel and the scrollbar own the offset.
        if follow.is_some()
            && !empty
            && let Some(p) = laid
                .shaped
                .visual_position_for_byte_index(laid.display.disp(sel.head), upstream)
        {
            // A block's first row brings its label into view with it.
            let strip = laid
                .shaped
                .row_for_index(laid.display.disp(sel.head), upstream)
                .map_or(px(0.0), |row| laid.shaped.strip(row.index));
            if p.y - strip < scroll_y {
                scroll_y = p.y - strip;
            } else if p.y + line_height > scroll_y + bounds.size.height {
                scroll_y = p.y + line_height - bounds.size.height;
            }
            scroll_y = scroll_y.clamp(px(0.0), max_y);
        }
        // A selection drag held past an edge: scroll part of a row a frame and
        // take the selection to the edge row.
        let mut dragged = None;
        if let Some(p) = drag {
            let past = if p.y < bounds.top() {
                p.y - bounds.top()
            } else {
                (p.y - bounds.bottom()).max(px(0.0))
            };
            let next =
                (scroll_y + past.clamp(-line_height, line_height) * 0.5).clamp(px(0.0), max_y);
            if next != scroll_y {
                scroll_y = next;
                window.request_animation_frame();
            }
            laid.origin = bounds.origin - point(px(0.0), scroll_y);
            let inset = themes::metrics::SPACE_1;
            let y = p.y.clamp(bounds.top() + inset, bounds.bottom() - inset);
            dragged = Some(laid.index_at(point(p.x, y)));
        }
        laid.origin = bounds.origin - point(px(0.0), scroll_y);
        self.input.update(cx, |i, cx| {
            let overflowed = i.scroll.get().max() > px(0.0);
            i.scroll.set(ScrollState {
                y: scroll_y,
                content_height: content_h,
                viewport: bounds,
            });
            // The scrollbar is built by `render`, before the text is measured:
            // draw once more when it has to appear or go. A notify during a
            // draw schedules no frame, so it waits for the draw to end.
            if overflowed != (i.scroll.get().max() > px(0.0)) {
                cx.spawn(async move |this, cx| this.update(cx, |_, cx| cx.notify()))
                    .detach();
            }
            if let Some(head) = dragged {
                let anchor = i.buf.selection().anchor;
                i.buf.set_selection(anchor, head);
                sel = i.buf.selection();
            }
            let generation = i.buf.selection_generation();
            if follow.is_some() || dragged.is_some() {
                i.followed = Some((generation, i.rev, upstream, bounds.size));
            }
        });
        let (selection, caret) = if empty {
            (
                Vec::new(),
                Some(Bounds::new(
                    bounds.origin + point(px(0.0), laid.shaped.strip(0)),
                    size(themes::metrics::LAYOUT_CARET, line_height),
                )),
            )
        } else {
            let sel_rects = laid
                .shaped
                .selection_bounds(
                    laid.display.disp(sel.range().start)..laid.display.disp(sel.range().end),
                )
                .into_iter()
                .map(|r| Bounds::new(laid.origin + r.origin, r.size))
                .collect();
            (
                sel_rects,
                sel.is_empty()
                    .then(|| laid.caret(sel.head, upstream))
                    .flatten(),
            )
        };
        let (decos, bars) = format
            .as_ref()
            .map(|f| f.decos(&laid, bounds.size.width))
            .unwrap_or_default();
        let images = Self::images(&laid, font_size, window, cx);
        // Under the labels' hitboxes: a press on one is not a press on the text.
        let hitbox = window.insert_hitbox(bounds, HitboxBehavior::Normal);
        let labels = format
            .as_ref()
            .map(|f| self.labels(f, &laid, bounds, window, cx))
            .unwrap_or_default();
        // The caret view, drawn after this element, paints at these bounds.
        let at = caret
            .filter(|_| self.blinking && focus.is_focused(window))
            .map(|c| (c, bounds));
        caret_slot.place(at, cx);
        let caret = caret.filter(|_| !self.blinking);
        // The token's fill, one rect per row it covers.
        let token_rects = token
            .map(|(r, t)| {
                laid.shaped
                    .selection_bounds(r)
                    .into_iter()
                    .map(|b| (Bounds::new(laid.origin + b.origin, b.size), t.background))
                    .collect()
            })
            .unwrap_or_default();
        Prepaint {
            laid: Some(laid),
            hitbox,
            selection,
            caret,
            images,
            token: token_rects,
            decos,
            bars,
            labels,
        }
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut (),
        pre: &mut Prepaint,
        window: &mut Window,
        cx: &mut App,
    ) {
        let focus = self.input.read(cx).focus.clone();
        let focused = focus.is_focused(window);
        window.handle_input(
            &focus,
            ElementInputHandler::new(bounds, self.input.clone()),
            cx,
        );
        window.set_cursor_style(CursorStyle::IBeam, &pre.hitbox);
        let colors = *cx.theme().colors();
        let text_color = window.text_style().color;
        let Some(laid) = pre.laid.take() else {
            return;
        };
        let origin = laid.origin;
        let mut labels = std::mem::take(&mut pre.labels);
        let images = &mut pre.images;
        if !pre.bars.is_empty() || !pre.decos.is_empty() {
            let wide = reach(bounds);
            window.with_content_mask(Some(ContentMask { bounds: wide }), |window| {
                for (r, color) in &pre.bars {
                    window.paint_quad(fill(*r, *color));
                }
                for d in &pre.decos {
                    let mut q = fill(d.rect, d.bg).corner_radii(d.radius);
                    if let Some(border) = d.border {
                        q = q.border_widths(px(1.0)).border_color(border);
                    }
                    window.paint_quad(q);
                }
            });
        }
        // A pill's padding reaches just past the text's own edge.
        let pad = themes::metrics::SPACE_1;
        let padded = Bounds::new(
            bounds.origin - point(pad, px(0.0)),
            size(bounds.size.width + pad * 2.0, bounds.size.height),
        );
        window.with_content_mask(Some(ContentMask { bounds: padded }), |window| {
            for (r, bg) in &pre.token {
                window.paint_quad(crate::chip::quad(*r, *bg));
            }
        });
        window.with_content_mask(Some(ContentMask { bounds }), |window| {
            if focused {
                for r in &pre.selection {
                    window.paint_quad(fill(*r, colors.text_accent.opacity(0.3)));
                }
            }
            let _ = laid.shaped.paint(origin, bounds, window, cx);
            for image in images.iter_mut() {
                image.paint(window, cx);
            }
            if focused && let Some(c) = pre.caret {
                window.paint_quad(fill(c, text_color));
            }
        });
        if !labels.is_empty() {
            let mask = Some(ContentMask {
                bounds: reach(bounds),
            });
            window.with_content_mask(mask, |window| {
                for label in &mut labels {
                    label.paint(window, cx);
                }
            });
        }
        let line_height = laid.line_height;
        self.input.update(cx, |i, _| i.set_laid(laid));

        // Only a box that scrolls listens: a listener is an allocation a frame.
        if self.input.read(cx).scroll.get().max() > px(0.0) {
            let hit = pre.hitbox.clone();
            let input = self.input.clone();
            window.on_mouse_event(move |e: &ScrollEvent, phase, window, cx| {
                if phase.bubble() && hit.should_handle_scroll(window) {
                    let d = e.delta.pixel_delta(line_height);
                    if d.y.abs() >= d.x.abs() && input.update(cx, |i, cx| i.wheel(d.y, cx)) {
                        cx.stop_propagation();
                    }
                }
            });
        }

        let hit = pre.hitbox.clone();
        let input = self.input.clone();
        window.on_mouse_event(move |e: &MouseDownEvent, phase, window, cx| {
            if phase.bubble() && e.button == MouseButton::Left && hit.is_hovered(window) {
                window.focus(&input.read(cx).focus.clone(), cx);
                input.update(cx, |i, cx| {
                    i.mouse_down(e.position, e.click_count, e.modifiers.shift, cx)
                });
                window.refresh();
            }
        });
        let input = self.input.clone();
        window.on_mouse_event(move |e: &MouseMoveEvent, phase, window, cx| {
            if phase.bubble()
                && e.pressed_button == Some(MouseButton::Left)
                && input.read(cx).selecting
            {
                input.update(cx, |i, cx| i.mouse_drag(e.position, cx));
                window.refresh();
            }
        });
        let input = self.input.clone();
        window.on_mouse_event(move |e: &MouseUpEvent, phase, _, cx| {
            if phase.bubble() && e.button == MouseButton::Left {
                input.update(cx, |i, _| i.mouse_up());
            }
        });
    }
}
