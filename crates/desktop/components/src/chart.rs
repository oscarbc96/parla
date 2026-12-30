//! Draws a [`Chart`] of a message with the theme's `chart` colours.
//!
//! The plot is one canvas; the texts around it are elements, except the
//! category labels, which are thinned by their measured width. Colour is never
//! the only mark: a legend names every series, series past the eighth colour
//! are dashed or hollow, and each category says its values on hover and to a
//! screen reader.

use std::ops::Range;
use std::sync::Arc;

use domain::{Chart, ChartKind, ChartSeries};
use gpui::{
    AnyElement, App, BorderStyle, Bounds, Hsla, IntoElement, PathBuilder, Pixels, Point,
    ShapedLine, SharedString, TextAlign, TextRun, Window, canvas, div, fill, point, prelude::*, px,
    quad, relative, size,
};
use i18n::Localizer;
use themes::metrics;

use crate::rich_text::RichColors;

/// Steps aimed for on the value axis.
const TICKS: f64 = 5.0;
/// Share of a category's band its bars may take.
const BAND_FILL: f32 = 0.7;
/// Segments of a whole circle.
const CIRCLE: f32 = 96.0;

/// The values marked on the value axis, lowest first: round numbers that cover
/// every value and zero. Whole values never get a fraction between them.
pub fn ticks(values: impl Iterator<Item = f64>) -> Vec<f64> {
    let (mut lo, mut hi, mut whole) = (0.0f64, 0.0f64, true);
    for v in values.filter(|v| v.is_finite()) {
        lo = lo.min(v);
        hi = hi.max(v);
        whole &= v.fract() == 0.0;
    }
    // Too close to zero to tell apart: they sit on the zero line.
    if hi - lo < 1e-300 {
        return vec![0.0, 1.0];
    }
    // Round steps would overflow.
    if hi - lo > 1e300 {
        let mut marks = vec![lo, 0.0, hi];
        marks.dedup();
        return marks;
    }
    let raw = (hi - lo) / TICKS;
    let power = raw.log10().floor() as i32;
    let unit = 10f64.powi(power);
    let mut step = [1.0, 2.0, 5.0, 10.0]
        .into_iter()
        .find(|m| m * unit >= raw)
        .unwrap_or(10.0)
        * unit;
    if whole {
        step = step.max(1.0);
    }
    let (first, last) = ((lo / step).floor() as i64, (hi / step).ceil() as i64);
    // `3 * 0.1` is not 0.3: round to the digits the step has.
    let digits = (1 - power).max(0) as usize;
    (first..=last)
        .map(|i| {
            let v = i as f64 * step;
            format!("{v:.digits$}").parse().unwrap_or(v)
        })
        .collect()
}

/// Where `v` stands on the axis `marks`, from 0 (its first) to 1 (its last).
/// Halves, because the whole range of an axis may overflow.
pub fn share(v: f64, marks: &[f64]) -> f32 {
    let (lo, hi) = (marks[0] / 2.0, marks[marks.len() - 1] / 2.0);
    ((v / 2.0 - lo) / (hi - lo)) as f32
}

/// The stretches of `values` without a gap.
pub fn runs(values: &[Option<f64>]) -> Vec<Range<usize>> {
    let mut out: Vec<Range<usize>> = Vec::new();
    for (i, v) in values.iter().enumerate() {
        if v.is_none() {
            continue;
        }
        match out.last_mut() {
            Some(r) if r.end == i => r.end = i + 1,
            _ => out.push(i..i + 1),
        }
    }
    out
}

/// Every how many categories a label fits, for `band` wide categories and a
/// widest label of `label`.
pub fn label_step(band: Pixels, label: Pixels) -> usize {
    if band <= px(0.0) {
        return 1;
    }
    (((label + metrics::SPACE_4) / band).ceil() as usize).max(1)
}

/// The slices of a pie as shares of the circle (0 to 1), with their category.
/// What is not a positive number has no slice.
pub fn slices(chart: &Chart) -> Vec<(usize, Range<f32>)> {
    let Some(s) = chart.series.first() else {
        return Vec::new();
    };
    let part = |v: &Option<f64>| v.filter(|v| v.is_finite() && *v > 0.0);
    let total: f64 = s.values.iter().filter_map(part).sum();
    let mut at = 0.0;
    s.values
        .iter()
        .enumerate()
        .filter_map(|(i, v)| {
            let from = at;
            at += part(v)? / total;
            Some((i, from as f32..at as f32))
        })
        .collect()
}

/// "Week 1: Open 4, Closed 2": category `i` in words, for a screen reader.
fn spoken(chart: &Chart, i: usize, l: &Localizer) -> String {
    let values: Vec<String> = chart
        .series
        .iter()
        .filter_map(|s| value(chart, s, i, l))
        .collect();
    format!("{}: {}", chart.categories[i], values.join(", "))
}

/// The value of `s` at `i`, named unless the title already says the name.
fn value(chart: &Chart, s: &ChartSeries, i: usize, l: &Localizer) -> Option<String> {
    let v = l.decimal(s.values.get(i).copied().flatten()?);
    Some(if s.name.is_empty() || s.name == chart.title {
        v
    } else {
        format!("{} {v}", s.name)
    })
}

fn tooltip(chart: &Chart, i: usize, l: &Localizer) -> String {
    let mut out = chart.categories[i].to_string();
    for v in chart.series.iter().filter_map(|s| value(chart, s, i, l)) {
        out.push('\n');
        out.push_str(&v);
    }
    out
}

// design: allow the return type, not a colour literal
fn hue(c: &RichColors, i: usize) -> Hsla {
    c.chart[i % c.chart.len()]
}

/// Whether series `i` reuses a hue, and so needs another mark.
fn repeats(c: &RichColors, i: usize) -> bool {
    i >= c.chart.len()
}

/// The fill under one of `n` lines: light enough that all of them overlapped
/// still show what is below.
// design: allow the return type, not a colour literal
fn wash(colour: Hsla, n: usize) -> Hsla {
    colour.opacity(1.0 / (n as f32 + 3.0))
}

fn swatch(c: &RichColors, i: usize) -> impl IntoElement {
    div()
        .flex_none()
        .size(metrics::SPACE_4)
        .rounded(metrics::radius_full())
        .border(metrics::border_width_hairline())
        .border_color(hue(c, i))
        .when(!repeats(c, i), |d| d.bg(hue(c, i)))
}

fn legend_item(c: &RichColors, i: usize, name: SharedString) -> gpui::Div {
    div()
        .flex()
        .items_center()
        .min_w_0()
        .gap(metrics::SPACE_3)
        .child(swatch(c, i))
        .child(div().min_w_0().child(name))
}

/// The chart, boxed. `next_id` numbers its elements: itself and one per
/// category.
pub fn render_chart(
    chart: &Arc<Chart>,
    c: &RichColors,
    localizer: &Arc<Localizer>,
    mut next_id: impl FnMut() -> (&'static str, usize),
) -> AnyElement {
    let mut label = chart.title.to_string();
    for name in chart.y_label.iter().chain(&chart.x_label) {
        label.push_str("; ");
        label.push_str(name);
    }
    for i in 0..chart.categories.len() {
        label.push_str("; ");
        label.push_str(&spoken(chart, i, localizer));
    }
    let body = if chart.kind == ChartKind::Pie {
        pie(chart, c, localizer)
    } else {
        plot(chart, c, localizer, &mut next_id)
    };
    div()
        .id(next_id())
        .role(gpui::Role::Image)
        .aria_label(label)
        .debug_selector(|| "rich-chart".into())
        .flex()
        .flex_col()
        .w_full()
        .min_w_0()
        .gap(metrics::SPACE_4)
        .p(metrics::SPACE_5)
        .rounded(metrics::radius_md())
        .border(metrics::border_width_hairline())
        .border_color(c.border)
        .bg(c.raised)
        .text_size(metrics::font_size_xs())
        .text_color(c.muted)
        .when(!chart.title.is_empty(), |d| {
            d.child(
                div()
                    .text_size(metrics::font_size_sm())
                    .font_weight(metrics::font_weight_bold())
                    .text_color(c.text)
                    .child(SharedString::from(chart.title.clone())),
            )
        })
        .child(body)
        .into_any_element()
}

fn pie(chart: &Arc<Chart>, c: &RichColors, l: &Localizer) -> AnyElement {
    let parts = slices(chart);
    let legend = parts.iter().map(|(i, _)| {
        let v = chart.series[0].values[*i].unwrap_or_default();
        div()
            .flex()
            .gap(metrics::SPACE_4)
            .child(legend_item(c, *i, chart.categories[*i].clone().into()))
            .child(
                div()
                    .flex_none()
                    .text_color(c.text)
                    .child(SharedString::from(l.decimal(v))),
            )
    });
    let legend = div()
        .flex()
        .flex_col()
        .min_w_0()
        .gap(metrics::SPACE_2)
        .children(legend);
    let c = *c;
    div()
        .flex()
        .flex_wrap()
        .items_center()
        .gap(metrics::SPACE_7)
        .child(
            canvas(
                |_, _, _| (),
                move |b, _, window, _| paint_pie(&parts, &c, b, window),
            )
            .flex_none()
            .size(metrics::LAYOUT_CHART_HEIGHT),
        )
        .child(legend)
        .into_any_element()
}

fn paint_pie(
    parts: &[(usize, Range<f32>)],
    c: &RichColors,
    b: Bounds<Pixels>,
    window: &mut Window,
) {
    let mid = b.center();
    let radius = b.size.width.min(b.size.height) / 2.0;
    let on_rim = |share: f32| {
        let (sin, cos) = (share * std::f32::consts::TAU).sin_cos();
        point(mid.x + radius * sin, mid.y - radius * cos)
    };
    for (i, share) in parts {
        let steps = ((share.end - share.start) * CIRCLE).ceil().max(1.0);
        let mut points = vec![mid];
        points.extend(
            (0..=steps as usize)
                .map(|s| on_rim(share.start + (share.end - share.start) * s as f32 / steps)),
        );
        let colour = hue(c, *i);
        let ground = if repeats(c, *i) {
            wash(colour, 1)
        } else {
            colour
        };
        polygon(&points, ground, window);
        if repeats(c, *i) {
            points.push(mid);
            line(&points, colour, false, window);
        }
    }
    // The gap between two slices is the ground showing through.
    if parts.len() > 1 {
        for (_, share) in parts {
            line(&[mid, on_rim(share.start)], c.raised, false, window);
        }
    }
}

fn plot(
    chart: &Arc<Chart>,
    c: &RichColors,
    localizer: &Arc<Localizer>,
    next_id: &mut impl FnMut() -> (&'static str, usize),
) -> AnyElement {
    let marks = ticks(
        chart
            .series
            .iter()
            .flat_map(|s| s.values.iter().flatten().copied()),
    );
    let height = metrics::LAYOUT_CHART_HEIGHT;
    let label_row = metrics::text_row(
        px(0.0),
        metrics::font_size_xs(),
        metrics::line_height_tight(),
    );
    // Each label is centred on its grid line, so it takes no height itself.
    let axis = div()
        .flex()
        .flex_col()
        .flex_none()
        .items_end()
        .justify_between()
        .h(height)
        .children(marks.iter().rev().map(|m| {
            div()
                .h(px(0.0))
                .flex()
                .items_center()
                .child(SharedString::from(localizer.decimal(*m)))
        }));
    // Under the canvas: the band of the hovered category is lit behind the marks.
    let bands = div()
        .absolute()
        .top_0()
        .left_0()
        .w_full()
        .h(height)
        .flex()
        .children((0..chart.categories.len()).map(|i| {
            let (chart, l) = (chart.clone(), localizer.clone());
            let hover = c.hover;
            div()
                .id(next_id())
                .debug_selector(move || format!("rich-chart-band-{i}"))
                .flex_1()
                .min_w_0()
                .h_full()
                .hover(move |s| s.bg(hover))
                .tooltip(crate::reactions::tooltip_lazy(move |_| {
                    tooltip(&chart, i, &l)
                }))
        }));
    let area = {
        let (chart, c) = (chart.clone(), *c);
        canvas(
            |_, _, _| (),
            move |b, _, window, app| {
                let grid = Bounds::new(b.origin, size(b.size.width, height));
                paint_plot(&chart, &marks, &c, grid, window);
                paint_categories(&chart, c.muted, grid, window, app);
            },
        )
        .absolute()
        .size_full()
    };
    let legend = chart.series.len() > 1
        || chart
            .series
            .first()
            .is_some_and(|s| !s.name.is_empty() && s.name != chart.title);
    let axis_name = |t: &Arc<str>| div().child(SharedString::from(t.clone()));
    div()
        .flex()
        .flex_col()
        .min_w_0()
        .gap(metrics::SPACE_4)
        .children(chart.y_label.as_ref().map(axis_name))
        .child(
            div()
                .flex()
                .gap(metrics::SPACE_4)
                .min_w_0()
                .py(metrics::SPACE_3)
                .line_height(relative(metrics::line_height_tight()))
                .child(axis)
                .child(
                    div()
                        .relative()
                        .flex_1()
                        .min_w_0()
                        .h(height + metrics::SPACE_3 + label_row)
                        .child(bands)
                        .child(area),
                ),
        )
        .children(
            chart
                .x_label
                .as_ref()
                .map(|t| axis_name(t).text_align(TextAlign::Center)),
        )
        .when(legend, |d| {
            d.child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap_x(metrics::SPACE_6)
                    .gap_y(metrics::SPACE_2)
                    .children(chart.series.iter().enumerate().map(|(i, s)| {
                        legend_item(c, i, s.name.clone().into())
                            .debug_selector(move || format!("rich-chart-series-{i}"))
                    })),
            )
        })
        .into_any_element()
}

/// The left edge of category `i` and the width of one, in `b`.
fn band(chart: &Chart, i: usize, b: Bounds<Pixels>) -> (Pixels, Pixels) {
    let w = b.size.width / chart.categories.len().max(1) as f32;
    (b.left() + w * i as f32, w)
}

fn paint_plot(
    chart: &Chart,
    marks: &[f64],
    c: &RichColors,
    b: Bounds<Pixels>,
    window: &mut Window,
) {
    let y = |v: f64| b.bottom() - b.size.height * share(v, marks);
    for m in marks {
        let colour = if *m == 0.0 {
            c.border_control
        } else {
            c.border
        };
        let row = Bounds::new(point(b.left(), y(*m).round()), size(b.size.width, px(1.0)));
        window.paint_quad(fill(row, colour));
    }
    let n = chart.series.len();
    if chart.kind == ChartKind::Bar {
        paint_bars(chart, c, b, y, window);
        return;
    }
    for (i, s) in chart.series.iter().enumerate() {
        let (colour, dashed) = (hue(c, i), repeats(c, i));
        for run in runs(&s.values) {
            let mut points: Vec<Point<Pixels>> = run
                .clone()
                .filter_map(|k| {
                    let (x, w) = band(chart, k, b);
                    Some(point(x + w / 2.0, y(s.values[k]?)))
                })
                .collect();
            if let [only] = points[..] {
                dot(only, colour, dashed, window);
                continue;
            }
            line(&points, colour, dashed, window);
            if chart.kind == ChartKind::Area {
                let (first, last) = (points[0].x, points[points.len() - 1].x);
                points.extend([point(last, y(0.0)), point(first, y(0.0))]);
                polygon(&points, wash(colour, n), window);
            }
        }
    }
}

fn paint_bars(
    chart: &Chart,
    c: &RichColors,
    b: Bounds<Pixels>,
    y: impl Fn(f64) -> Pixels,
    window: &mut Window,
) {
    let n = chart.series.len().max(1) as f32;
    let (_, whole) = band(chart, 0, b);
    let slot = (whole * BAND_FILL / n).min(metrics::SPACE_8);
    // Neighbours keep a gap unless they are too thin to lose one.
    let gap = metrics::SPACE_1.min(slot / 4.0);
    for (i, s) in chart.series.iter().enumerate() {
        for (k, v) in s.values.iter().enumerate().take(chart.categories.len()) {
            let Some(v) = *v else { continue };
            let (x, w) = band(chart, k, b);
            let left = x + (w - slot * n) / 2.0 + slot * i as f32;
            let (end, base) = (y(v), y(0.0));
            let bar = Bounds::new(
                point(left, end.min(base)),
                size(slot - gap, (end - base).abs()),
            );
            let r = metrics::radius_xs()
                .min(bar.size.width / 2.0)
                .min(bar.size.height);
            let none = px(0.0);
            let corners = if v < 0.0 {
                gpui::Corners {
                    top_left: none,
                    top_right: none,
                    bottom_right: r,
                    bottom_left: r,
                }
            } else {
                gpui::Corners {
                    top_left: r,
                    top_right: r,
                    bottom_right: none,
                    bottom_left: none,
                }
            };
            let colour = hue(c, i);
            let ground = if repeats(c, i) {
                wash(colour, 1)
            } else {
                colour
            };
            window.paint_quad(quad(
                bar,
                corners,
                ground,
                px(1.0),
                colour,
                BorderStyle::Solid,
            ));
        }
    }
}

fn paint_categories(
    chart: &Chart,
    colour: Hsla,
    grid: Bounds<Pixels>,
    window: &mut Window,
    app: &mut App,
) {
    if chart.categories.is_empty() {
        return;
    }
    let style = window.text_style();
    let font_size = style.font_size.to_pixels(window.rem_size());
    let shaped: Vec<ShapedLine> = chart
        .categories
        .iter()
        .map(|t| {
            let t = if t.contains('\n') {
                SharedString::from(t.replace('\n', " "))
            } else {
                t.clone().into()
            };
            let run = TextRun {
                len: t.len(),
                font: style.font(),
                color: colour,
                background_color: None,
                underline: None,
                strikethrough: None,
            };
            window.text_system().shape_line(t, font_size, &[run], None)
        })
        .collect();
    let widest = shaped.iter().fold(px(0.0), |w, l| w.max(l.width()));
    let (_, w) = band(chart, 0, grid);
    let row = metrics::text_row(px(0.0), font_size, metrics::line_height_tight());
    let top = grid.bottom() + metrics::SPACE_3;
    let clip = Bounds::new(point(grid.left(), top), size(grid.size.width, row));
    window.with_content_mask(Some(gpui::ContentMask { bounds: clip }), |window| {
        // The outer labels stay inside the plot, which can push them onto the next.
        let mut free = grid.left();
        for (i, l) in shaped.iter().enumerate().step_by(label_step(w, widest)) {
            let (x, w) = band(chart, i, grid);
            let left = (x + (w - l.width()) / 2.0)
                .min(grid.right() - l.width())
                .max(grid.left());
            if left < free {
                continue;
            }
            free = left + l.width() + metrics::SPACE_4;
            let _ = l.paint(point(left, top), row, TextAlign::Left, None, window, app);
        }
    });
}

fn line(points: &[Point<Pixels>], colour: Hsla, dashed: bool, window: &mut Window) {
    let mut path = PathBuilder::stroke(metrics::SPACE_1);
    if dashed {
        path = path.dash_array(&[metrics::SPACE_3, metrics::SPACE_2]);
    }
    path.add_polygon(points, false);
    if let Ok(path) = path.build() {
        window.paint_path(path, colour);
    }
}

fn polygon(points: &[Point<Pixels>], colour: Hsla, window: &mut Window) {
    let mut path = PathBuilder::fill();
    path.add_polygon(points, true);
    if let Ok(path) = path.build() {
        window.paint_path(path, colour);
    }
}

/// A value with a gap on both sides, which no line reaches.
fn dot(at: Point<Pixels>, colour: Hsla, hollow: bool, window: &mut Window) {
    let d = metrics::SPACE_4;
    let b = Bounds::new(point(at.x - d / 2.0, at.y - d / 2.0), size(d, d));
    let ground = if hollow { wash(colour, 1) } else { colour };
    window.paint_quad(quad(
        b,
        d / 2.0,
        ground,
        px(1.0),
        colour,
        BorderStyle::Solid,
    ));
}
