//! Draw a decoded scene as a small, safe SVG.

use std::fmt::Write as _;

use crate::scene::{Element, ElementKind, Scene};

/// Largest thumbnail, in pixels.
pub const MAX_WIDTH: f64 = 480.0;
pub const MAX_HEIGHT: f64 = 270.0;
/// Largest SVG, in bytes.
pub const MAX_SVG_BYTES: usize = 256 * 1024;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Thumb {
    pub svg: String,
    /// Some elements were left out to stay under [`MAX_SVG_BYTES`].
    pub truncated: bool,
}

/// Space around the drawing, in scene units.
/// Elements that may fail to fit the SVG budget before the rest is skipped.
const MAX_MISSES: usize = 8;
const PAD: f64 = 8.0;
/// Scene coordinates are clamped to this, so hostile numbers stay finite.
const LIMIT: f64 = 1.0e6;
/// A very small drawing is not blown up past this factor.
const MAX_UPSCALE: f64 = 4.0;
const MAX_TEXT_CHARS: usize = 2000;
const DEFAULT_STROKE: &str = "#1e1e1e";

/// Render the non-deleted elements. Only fixed element tags are written: no
/// scripts, styles, links, images or foreign objects, colours are checked and
/// text is escaped.
pub fn render(scene: &Scene) -> Thumb {
    let live: Vec<&Element> = scene.elements.iter().filter(|e| !e.is_deleted).collect();
    let Some((min_x, min_y, max_x, max_y)) = bounds(&live) else {
        return Thumb {
            svg: "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"16\" height=\"16\" viewBox=\"0 0 16 16\"></svg>".into(),
            truncated: false,
        };
    };
    let (vx, vy) = (min_x - PAD, min_y - PAD);
    let (vw, vh) = (max_x - min_x + 2.0 * PAD, max_y - min_y + 2.0 * PAD);
    let scale = (MAX_WIDTH / vw).min(MAX_HEIGHT / vh).min(MAX_UPSCALE);
    let width = (vw * scale).round().clamp(1.0, MAX_WIDTH);
    let height = (vh * scale).round().clamp(1.0, MAX_HEIGHT);
    let mut svg = format!(
        "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"{}\" height=\"{}\" viewBox=\"{} {} {} {}\">",
        num(width),
        num(height),
        num(vx),
        num(vy),
        num(vw),
        num(vh),
    );
    const FOOTER: &str = "</svg>";
    let budget = MAX_SVG_BYTES - FOOTER.len();
    let mut truncated = false;
    let mut misses = 0usize;
    for element in live {
        let Some(markup) = draw(element) else {
            continue;
        };
        if svg.len() + markup.len() > budget {
            truncated = true;
            misses += 1;
            // Past the budget, building the rest of a big scene is wasted work:
            // give up after a few elements that do not fit.
            if misses >= MAX_MISSES {
                break;
            }
            continue;
        }
        svg.push_str(&markup);
    }
    svg.push_str(FOOTER);
    Thumb { svg, truncated }
}

fn clamp(v: f64) -> f64 {
    if v.is_finite() {
        v.clamp(-LIMIT, LIMIT)
    } else {
        0.0
    }
}

/// One decimal, no trailing zeros, never `NaN` or `-0`.
fn num(v: f64) -> String {
    let mut s = format!("{:.1}", clamp(v));
    if s.contains('.') {
        s.truncate(s.trim_end_matches('0').trim_end_matches('.').len());
    }
    if s == "-0" { "0".into() } else { s }
}

/// The element's box `(x, y, w, h)` with a positive size, in clamped units.
fn rect_of(e: &Element) -> (f64, f64, f64, f64) {
    let (x, y, w, h) = (clamp(e.x), clamp(e.y), clamp(e.width), clamp(e.height));
    (x.min(x + w), y.min(y + h), w.abs(), h.abs())
}

/// Absolute points of a line-like element; a diagonal when it has none.
fn abs_points(e: &Element) -> Vec<(f64, f64)> {
    let (x, y) = (clamp(e.x), clamp(e.y));
    if e.points.is_empty() {
        return vec![(x, y), (x + clamp(e.width), y + clamp(e.height))];
    }
    e.points
        .iter()
        .map(|(px, py)| (x + clamp(*px), y + clamp(*py)))
        .collect()
}

fn is_linear(kind: ElementKind) -> bool {
    matches!(
        kind,
        ElementKind::Line | ElementKind::Arrow | ElementKind::Freedraw
    )
}

fn angle(e: &Element) -> f64 {
    if e.angle.is_finite() { e.angle } else { 0.0 }
}

/// The box of the element's drawing, rotated about its centre.
fn element_bounds(e: &Element) -> (f64, f64, f64, f64) {
    let (min_x, min_y, max_x, max_y) = if is_linear(e.kind) {
        let pts = abs_points(e);
        pts.iter()
            .fold((f64::MAX, f64::MAX, f64::MIN, f64::MIN), |a, p| {
                (a.0.min(p.0), a.1.min(p.1), a.2.max(p.0), a.3.max(p.1))
            })
    } else {
        let (x, y, w, h) = rect_of(e);
        (x, y, x + w, y + h)
    };
    let a = angle(e);
    if a.abs() < 1e-6 {
        return (min_x, min_y, max_x, max_y);
    }
    let (cx, cy) = ((min_x + max_x) / 2.0, (min_y + max_y) / 2.0);
    let (sin, cos) = a.sin_cos();
    [
        (min_x, min_y),
        (max_x, min_y),
        (max_x, max_y),
        (min_x, max_y),
    ]
    .iter()
    .map(|(px, py)| {
        let (dx, dy) = (px - cx, py - cy);
        (cx + dx * cos - dy * sin, cy + dx * sin + dy * cos)
    })
    .fold((f64::MAX, f64::MAX, f64::MIN, f64::MIN), |a, p| {
        (a.0.min(p.0), a.1.min(p.1), a.2.max(p.0), a.3.max(p.1))
    })
}

fn bounds(live: &[&Element]) -> Option<(f64, f64, f64, f64)> {
    live.iter()
        .map(|e| element_bounds(e))
        .reduce(|a, b| (a.0.min(b.0), a.1.min(b.1), a.2.max(b.2), a.3.max(b.3)))
}

/// A colour that is safe in an attribute: a hex colour or a plain colour name.
fn colour(value: &str, fallback: &str) -> String {
    let v = value.trim();
    if v.eq_ignore_ascii_case("transparent") {
        return "none".into();
    }
    let hex = v.strip_prefix('#').is_some_and(|h| {
        matches!(h.len(), 3 | 4 | 6 | 8) && h.bytes().all(|b| b.is_ascii_hexdigit())
    });
    let named = (3..=20).contains(&v.len()) && v.bytes().all(|b| b.is_ascii_alphabetic());
    if hex || named {
        v.to_ascii_lowercase()
    } else {
        fallback.into()
    }
}

fn escape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars().take(MAX_TEXT_CHARS) {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            '\t' => out.push(' '),
            '\n' => out.push('\n'),
            c if c.is_control() => {}
            c => out.push(c),
        }
    }
    out
}

fn points_attr(points: &[(f64, f64)]) -> String {
    let mut s = String::with_capacity(points.len() * 12);
    for (i, (x, y)) in points.iter().enumerate() {
        if i > 0 {
            s.push(' ');
        }
        let _ = write!(s, "{},{}", num(*x), num(*y));
    }
    s
}

/// The markup of one element, or `None` when there is nothing to draw.
fn draw(e: &Element) -> Option<String> {
    let stroke = colour(&e.stroke_color, DEFAULT_STROKE);
    let fill = colour(&e.background_color, "none");
    let sw = if e.stroke_width.is_finite() {
        e.stroke_width.clamp(0.5, 20.0)
    } else {
        2.0
    };
    let paint = format!(
        "fill=\"{fill}\" stroke=\"{stroke}\" stroke-width=\"{}\"",
        num(sw)
    );
    let line_paint = format!(
        "fill=\"none\" stroke=\"{stroke}\" stroke-width=\"{}\" stroke-linecap=\"round\" stroke-linejoin=\"round\"",
        num(sw)
    );
    let (x, y, w, h) = rect_of(e);
    let (min_x, min_y, max_x, max_y) = {
        let b = element_bounds_unrotated(e);
        (b.0, b.1, b.2, b.3)
    };
    let a = angle(e);
    let transform = if a.abs() < 1e-6 {
        String::new()
    } else {
        format!(
            " transform=\"rotate({} {} {})\"",
            num(a.to_degrees()),
            num((min_x + max_x) / 2.0),
            num((min_y + max_y) / 2.0)
        )
    };
    let body = match e.kind {
        ElementKind::Rectangle => {
            format!(
                "<rect x=\"{}\" y=\"{}\" width=\"{}\" height=\"{}\" {paint}",
                num(x),
                num(y),
                num(w),
                num(h)
            )
        }
        ElementKind::Image => format!(
            "<rect x=\"{}\" y=\"{}\" width=\"{}\" height=\"{}\" fill=\"none\" stroke=\"#868e96\" stroke-width=\"1\" stroke-dasharray=\"4 3\"",
            num(x),
            num(y),
            num(w),
            num(h)
        ),
        ElementKind::Ellipse => format!(
            "<ellipse cx=\"{}\" cy=\"{}\" rx=\"{}\" ry=\"{}\" {paint}",
            num(x + w / 2.0),
            num(y + h / 2.0),
            num(w / 2.0),
            num(h / 2.0)
        ),
        ElementKind::Diamond => {
            let pts = [
                (x + w / 2.0, y),
                (x + w, y + h / 2.0),
                (x + w / 2.0, y + h),
                (x, y + h / 2.0),
            ];
            format!("<polygon points=\"{}\" {paint}", points_attr(&pts))
        }
        ElementKind::Line | ElementKind::Freedraw => {
            format!(
                "<polyline points=\"{}\" {line_paint}",
                points_attr(&abs_points(e))
            )
        }
        ElementKind::Arrow => {
            let pts = abs_points(e);
            let mut s = format!("<polyline points=\"{}\" {line_paint}", points_attr(&pts));
            if let Some(head) = arrow_head(&pts, sw) {
                let _ = write!(
                    s,
                    "{transform}/><polyline points=\"{}\" {line_paint}",
                    points_attr(&head)
                );
            }
            s
        }
        ElementKind::Text => return draw_text(e, &stroke, &transform),
    };
    Some(format!("{body}{transform}/>"))
}

/// The box before rotation, which is also the rotation centre.
fn element_bounds_unrotated(e: &Element) -> (f64, f64, f64, f64) {
    if is_linear(e.kind) {
        abs_points(e)
            .iter()
            .fold((f64::MAX, f64::MAX, f64::MIN, f64::MIN), |a, p| {
                (a.0.min(p.0), a.1.min(p.1), a.2.max(p.0), a.3.max(p.1))
            })
    } else {
        let (x, y, w, h) = rect_of(e);
        (x, y, x + w, y + h)
    }
}

/// The two barbs of an arrow head at the last point.
fn arrow_head(pts: &[(f64, f64)], stroke_width: f64) -> Option<[(f64, f64); 3]> {
    let tip = *pts.last()?;
    let from = pts
        .iter()
        .rev()
        .skip(1)
        .find(|p| (p.0 - tip.0).hypot(p.1 - tip.1) > 0.5)?;
    let (dx, dy) = (from.0 - tip.0, from.1 - tip.1);
    let len = dx.hypot(dy);
    let size = (len / 2.0).min(10.0 + stroke_width * 2.0);
    let (ux, uy) = (dx / len, dy / len);
    let barb = |sign: f64| {
        let (sin, cos) = (sign * 0.5f64).sin_cos();
        (
            tip.0 + size * (ux * cos - uy * sin),
            tip.1 + size * (ux * sin + uy * cos),
        )
    };
    Some([barb(1.0), tip, barb(-1.0)])
}

fn draw_text(e: &Element, stroke: &str, transform: &str) -> Option<String> {
    let text = escape(e.text.as_deref()?);
    let lines: Vec<&str> = text.split('\n').collect();
    if lines.iter().all(|l| l.trim().is_empty()) {
        return None;
    }
    let (x, y, _, h) = rect_of(e);
    let font = (h / lines.len() as f64).clamp(4.0, 200.0);
    let fill = if stroke == "none" {
        DEFAULT_STROKE
    } else {
        stroke
    };
    let mut s = format!(
        "<text x=\"{}\" y=\"{}\" font-size=\"{}\" font-family=\"sans-serif\" fill=\"{fill}\"{transform} xml:space=\"preserve\">",
        num(x),
        num(y + font * 0.8),
        num(font)
    );
    for (i, line) in lines.iter().enumerate() {
        if i == 0 {
            let _ = write!(s, "<tspan>{line}</tspan>");
        } else {
            let _ = write!(
                s,
                "<tspan x=\"{}\" dy=\"{}\">{line}</tspan>",
                num(x),
                num(font)
            );
        }
    }
    s.push_str("</text>");
    Some(s)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scene::{self, Element, ElementKind};

    fn fixture(name: &str) -> Scene {
        let path = format!("{}/tests/fixtures/{name}.json", env!("CARGO_MANIFEST_DIR"));
        scene::from_json(&std::fs::read(path).unwrap()).unwrap()
    }

    /// Compare with `tests/fixtures/<name>.svg`; `UPDATE_SNAPSHOTS=1` rewrites it.
    fn snapshot(name: &str) {
        let thumb = render(&fixture(name));
        assert!(!thumb.truncated);
        assert_safe(&thumb.svg);
        let path = format!("{}/tests/fixtures/{name}.svg", env!("CARGO_MANIFEST_DIR"));
        if std::env::var_os("UPDATE_SNAPSHOTS").is_some() {
            std::fs::write(&path, format!("{}\n", thumb.svg)).unwrap();
        }
        // The file ends with a newline (repo lint); the thumbnail does not.
        let expected = std::fs::read_to_string(&path).expect("run with UPDATE_SNAPSHOTS=1");
        assert_eq!(
            thumb.svg,
            expected.trim_end_matches('\n'),
            "{name}.svg changed"
        );
    }

    fn assert_safe(svg: &str) {
        let lower = svg.to_ascii_lowercase();
        for banned in [
            "<script",
            "<image",
            "foreignobject",
            "href",
            "javascript",
            "onload",
            "<style",
            "<use",
            "nan",
            "inf",
            "http://",
            "data:",
        ] {
            let hit = if banned == "http://" {
                lower
                    .replace("http://www.w3.org/2000/svg", "")
                    .contains(banned)
            } else {
                lower.contains(banned)
            };
            assert!(!hit, "{banned} in {svg}");
        }
        assert!(svg.starts_with("<svg xmlns=\"http://www.w3.org/2000/svg\""));
        assert!(svg.ends_with("</svg>"));
    }

    fn size(svg: &str) -> (f64, f64) {
        let attr = |name: &str| -> f64 {
            let start = svg.find(&format!(" {name}=\"")).unwrap() + name.len() + 3;
            let end = svg[start..].find('"').unwrap() + start;
            svg[start..end].parse().unwrap()
        };
        (attr("width"), attr("height"))
    }

    fn rect(x: f64, y: f64, w: f64, h: f64) -> Element {
        Element {
            kind: ElementKind::Rectangle,
            x,
            y,
            width: w,
            height: h,
            angle: 0.0,
            points: vec![],
            stroke_color: "#000".into(),
            background_color: "transparent".into(),
            stroke_width: 2.0,
            text: None,
            is_deleted: false,
        }
    }

    #[test]
    fn shapes_snapshot() {
        snapshot("shapes");
    }

    #[test]
    fn lines_snapshot() {
        snapshot("lines");
    }

    #[test]
    fn text_snapshot() {
        snapshot("text");
    }

    #[test]
    fn deleted_elements_do_not_count_or_draw() {
        let t = render(&fixture("shapes"));
        assert!(!t.svg.contains("#ff0000"));
        // The deleted box sits at 0,0; the view starts at the live shapes.
        assert!(t.svg.contains("viewBox=\"92 92 "), "{}", t.svg);
    }

    #[test]
    fn fits_the_box_and_keeps_the_aspect() {
        for (w, h) in [
            (1000.0, 100.0),
            (100.0, 1000.0),
            (10.0, 10.0),
            (4800.0, 2700.0),
            (1.0, 5000.0),
        ] {
            let t = render(&Scene {
                elements: vec![rect(5.0, 7.0, w, h)],
            });
            let (pw, ph) = size(&t.svg);
            assert!(pw <= MAX_WIDTH && ph <= MAX_HEIGHT, "{w}x{h} -> {pw}x{ph}");
            assert!(pw >= 1.0 && ph >= 1.0);
            if w >= 100.0 && h >= 100.0 {
                let want = (w + 16.0) / (h + 16.0);
                assert!((pw / ph - want).abs() / want < 0.05, "{w}x{h} -> {pw}x{ph}");
            }
        }
    }

    #[test]
    fn empty_scene_is_a_valid_small_svg() {
        for scene in [
            Scene::default(),
            Scene {
                elements: vec![Element {
                    is_deleted: true,
                    ..rect(0.0, 0.0, 5.0, 5.0)
                }],
            },
        ] {
            let t = render(&scene);
            assert_safe(&t.svg);
            assert!(!t.truncated);
            let (w, h) = size(&t.svg);
            assert!(w <= MAX_WIDTH && h <= MAX_HEIGHT);
        }
    }

    #[test]
    fn hostile_numbers_and_colours_are_neutralised() {
        let mut e = rect(f64::MAX, -f64::MAX, f64::MAX, 1e300);
        e.angle = f64::INFINITY;
        e.stroke_width = f64::NAN;
        e.stroke_color = "\"/><script>alert(1)</script>".into();
        e.background_color = "url(#x)".into();
        let t = render(&Scene {
            elements: vec![e, rect(0.0, 0.0, 10.0, 10.0)],
        });
        assert_safe(&t.svg);
        assert!(!t.svg.contains("url("));
    }

    #[test]
    fn text_is_escaped() {
        let mut e = rect(0.0, 0.0, 100.0, 30.0);
        e.kind = ElementKind::Text;
        e.text = Some("a<b>&\"c\"'d' \u{0}\u{7}x".into());
        let t = render(&Scene { elements: vec![e] });
        assert!(
            t.svg
                .contains("a&lt;b&gt;&amp;&quot;c&quot;&apos;d&apos; x"),
            "{}",
            t.svg
        );
        assert_safe(&t.svg);
    }

    #[test]
    fn output_is_capped_and_reports_dropped_elements() {
        let mut e = rect(0.0, 0.0, 1000.0, 1000.0);
        e.kind = ElementKind::Freedraw;
        e.points = (0..2000)
            .map(|i| (f64::from(i) * 0.37, f64::from(i % 97) * 1.13))
            .collect();
        let scene = Scene {
            elements: vec![e; 100],
        };
        let t = render(&scene);
        assert!(t.truncated);
        assert!(t.svg.len() <= MAX_SVG_BYTES, "{}", t.svg.len());
        assert!(t.svg.contains("<polyline"));
        assert_safe(&t.svg);
    }

    #[test]
    fn building_stops_once_the_budget_is_spent() {
        let mut big = rect(0.0, 0.0, 1000.0, 1000.0);
        big.kind = ElementKind::Freedraw;
        big.points = (0..2000)
            .map(|i| (f64::from(i) * 0.37, f64::from(i % 97) * 1.13))
            .collect();
        let mut elements = vec![big; 200];
        elements.push(rect(0.0, 0.0, 10.0, 10.0));
        let t = render(&Scene { elements });
        assert!(t.truncated);
        assert!(!t.svg.contains("<rect"), "the tail was still drawn");
        assert!(t.svg.len() <= MAX_SVG_BYTES);
    }

    #[test]
    fn a_single_oversized_element_is_dropped_not_cut() {
        let mut e = rect(0.0, 0.0, 10.0, 10.0);
        e.kind = ElementKind::Freedraw;
        e.points = (0..200_000)
            .map(|i| (f64::from(i) * 0.31, f64::from(i) * 0.17))
            .collect();
        let t = render(&Scene {
            elements: vec![e, rect(0.0, 0.0, 10.0, 10.0)],
        });
        assert!(t.truncated);
        assert!(t.svg.len() <= MAX_SVG_BYTES);
        assert!(t.svg.contains("<rect"));
        assert_safe(&t.svg);
    }
}
