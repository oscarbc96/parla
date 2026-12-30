// Modified by the Parla contributors: scaling an element.
//! Elements painted scaled about a point: a menu that grows from its button,
//! a pill that pops.
//!
//! Only the paint is scaled. Layout, hit testing, focus and accessibility keep
//! the element where it is laid out, so a click lands where it will land once
//! the motion is over. Text is not rendered again at each size: its glyphs keep
//! the tiles they have at rest and carry the scale as a transformation, as an
//! SVG's sprite does.
//!
//! The scale is applied in one place, as a primitive enters the scene, and an
//! element that is not scaled pays one test there. What was clipped outside the
//! element stays clipped where it was. A view under a scale is drawn afresh,
//! neither reused nor kept in a scroll layer, until it is back at rest. A
//! deferred draw is painted after, and so outside, the element it is in: scale
//! the element inside it instead.

use crate::{
    Bounds, ContentMask, FillRule, Path, PathBuilder, PathCurve, Pixels, Point, ScaledPixels,
    TransformationMatrix, Window, point, scene::Primitive,
};

/// The smallest factor an element is painted at: at nothing at all, the clip
/// around it could not be told in its own pixels.
const SMALLEST: f32 = 0.001;

/// What `InteractiveElement::scale` asks for: the factor, and the point that
/// stays put as a fraction of the element's bounds.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct ElementScale {
    factor: f32,
    origin: Point<f32>,
}

impl ElementScale {
    /// `None` at a factor of one, or one that is no number: nothing to scale.
    pub(crate) fn new(factor: f32, origin: Point<f32>) -> Option<Self> {
        (factor.is_finite() && factor != 1.).then_some(Self {
            factor: factor.max(SMALLEST),
            origin,
        })
    }
}

/// The scale the primitives painted now get, in device pixels: `p` lands at
/// `p * factor + offset`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct PaintScale {
    factor: f32,
    offset: Point<f32>,
    /// The content mask around the scaled element, which does not scale.
    clip: Bounds<ScaledPixels>,
}

impl PaintScale {
    pub(crate) fn matrix(&self) -> TransformationMatrix {
        TransformationMatrix {
            rotation_scale: [[self.factor, 0.], [0., self.factor]],
            translation: [self.offset.x, self.offset.y],
        }
    }

    pub(crate) fn length(&self, length: ScaledPixels) -> ScaledPixels {
        ScaledPixels(length.0 * self.factor)
    }

    pub(crate) fn bounds(&self, bounds: Bounds<ScaledPixels>) -> Bounds<ScaledPixels> {
        Bounds {
            origin: point(
                ScaledPixels(bounds.origin.x.0 * self.factor + self.offset.x),
                ScaledPixels(bounds.origin.y.0 * self.factor + self.offset.y),
            ),
            size: bounds.size.map(|length| self.length(length)),
        }
    }

    /// `bounds` scaled, with a hairline kept a device pixel thick: thinner, it
    /// would fall between two rows of pixels and flicker as it moves.
    fn painted(&self, bounds: Bounds<ScaledPixels>) -> Bounds<ScaledPixels> {
        let mut painted = self.bounds(bounds);
        for (length, was) in [
            (&mut painted.size.width, bounds.size.width),
            (&mut painted.size.height, bounds.size.height),
        ] {
            if was.0 >= 1. {
                length.0 = length.0.max(1.);
            }
        }
        painted
    }

    fn mask(&self, mask: &mut ContentMask<ScaledPixels>) {
        mask.bounds = self.bounds(mask.bounds).intersect(&self.clip);
    }

    fn matrix_after(&self, transformation: &mut TransformationMatrix) {
        *transformation = self.matrix().compose(*transformation);
    }

    /// Scales everything `primitive` carries, its content mask included.
    pub(crate) fn apply(&self, primitive: &mut Primitive) {
        match primitive {
            Primitive::Shadow(shadow) => {
                shadow.blur_radius = self.length(shadow.blur_radius);
                shadow.bounds = self.bounds(shadow.bounds);
                shadow.corner_radii = shadow.corner_radii.map(|radius| self.length(*radius));
                shadow.shape_bounds = self.bounds(shadow.shape_bounds);
                shadow.shape_corner_radii =
                    shadow.shape_corner_radii.map(|radius| self.length(*radius));
                self.mask(&mut shadow.content_mask);
            }
            Primitive::Quad(quad) => {
                quad.bounds = self.painted(quad.bounds);
                quad.corner_radii = quad.corner_radii.map(|radius| self.length(*radius));
                quad.border_widths = quad.border_widths.map(|width| self.length(*width));
                self.mask(&mut quad.content_mask);
            }
            // `Window::paint_path` scales the curves: a painted path's tiles
            // are cut for the pixels it covers.
            Primitive::Path(_) => {}
            Primitive::Underline(underline) => {
                underline.bounds = self.painted(underline.bounds);
                underline.thickness = self.length(underline.thickness);
                underline.wave_thickness = self.length(underline.wave_thickness);
                self.mask(&mut underline.content_mask);
            }
            Primitive::MonochromeSprite(sprite) => {
                self.matrix_after(&mut sprite.transformation);
                self.mask(&mut sprite.content_mask);
            }
            Primitive::SubpixelSprite(sprite) => {
                self.matrix_after(&mut sprite.transformation);
                self.mask(&mut sprite.content_mask);
            }
            Primitive::PolychromeSprite(sprite) => {
                sprite.bounds = self.bounds(sprite.bounds);
                sprite.corner_radii = sprite.corner_radii.map(|radius| self.length(*radius));
                self.mask(&mut sprite.content_mask);
            }
            Primitive::Surface(surface) => {
                surface.bounds = self.bounds(surface.bounds);
                self.mask(&mut surface.content_mask);
            }
            // The platform lays its view out at these bounds: only what shows
            // of it is scaled.
            Primitive::NativeView(native_view) => self.mask(&mut native_view.content_mask),
        }
    }
}

/// Whether what is painted now is scaled.
pub(crate) fn is_scaled(window: &Window) -> bool {
    window.next_frame.scene.fast_scale.is_some()
}

/// `path` and the mask it is painted within, scaled as the element around it.
pub(crate) fn place_path(
    window: &Window,
    path: Path,
    content_mask: ContentMask<Pixels>,
) -> (Path, ContentMask<Pixels>) {
    let Some(scale) = window.next_frame.scene.fast_scale else {
        return (path, content_mask);
    };
    let device = window.scale_factor();
    let place = |p: Point<f32>| {
        point(
            p.x * scale.factor + scale.offset.x / device,
            p.y * scale.factor + scale.offset.y / device,
        )
    };
    let grow = |v: Point<f32>| point(v.x * scale.factor, v.y * scale.factor);
    let curves = PathBuilder::fast_curves(&path)
        .iter()
        .map(|curve| PathCurve {
            p0: place(curve.p0),
            p1: place(curve.p1),
            a: grow(curve.a),
            b: grow(curve.b),
            ..*curve
        })
        .collect();
    let rule = if path.even_odd() {
        FillRule::EvenOdd
    } else {
        FillRule::NonZero
    };
    let mut mask = content_mask.scale(device);
    scale.mask(&mut mask);
    let bounds = mask.bounds.map(|length| Pixels(length.0 / device));
    (Path::from_curves(curves, rule), ContentMask { bounds })
}

impl Window {
    /// Prepaints what `f` prepaints as part of an element painted scaled:
    /// where it is laid out, and never from the last frame.
    pub(crate) fn with_scaled_prepaint<R>(
        &mut self,
        scale: Option<ElementScale>,
        f: impl FnOnce(&mut Self) -> R,
    ) -> R {
        let outer = self.fast_scaled;
        self.fast_scaled |= scale.is_some();
        let result = f(self);
        self.fast_scaled = outer;
        result
    }

    /// Paints what `f` paints scaled, about a point of `bounds`. Nested scales
    /// compose.
    pub(crate) fn with_scaled_paint<R>(
        &mut self,
        scale: Option<ElementScale>,
        bounds: Bounds<Pixels>,
        f: impl FnOnce(&mut Self) -> R,
    ) -> R {
        let Some(ElementScale { factor, origin }) = scale else {
            return f(self);
        };
        let device = self.scale_factor();
        // Where the element's own pixels land in those around it.
        let fixed = |start: Pixels, length: Pixels, fraction: f32| {
            (start.0 + length.0 * fraction) * (1. - factor)
        };
        let offset = point(
            fixed(bounds.origin.x, bounds.size.width, origin.x),
            fixed(bounds.origin.y, bounds.size.height, origin.y),
        );

        let around = self.next_frame.scene.fast_scale;
        let mut clip = self.snapped_content_mask();
        let (outer_factor, outer_offset) = match &around {
            Some(around) => {
                around.mask(&mut clip);
                (around.factor, around.offset)
            }
            None => (1., Point::default()),
        };
        self.next_frame.scene.fast_scale = Some(PaintScale {
            factor: outer_factor * factor,
            offset: point(
                offset.x * device * outer_factor + outer_offset.x,
                offset.y * device * outer_factor + outer_offset.y,
            ),
            clip: clip.bounds,
        });

        // The mask around the element, in the element's own pixels, so that
        // nothing that shows once scaled is culled before.
        let mask = self.content_mask().bounds;
        self.content_mask_stack.push(ContentMask {
            bounds: Bounds {
                origin: point(
                    Pixels((mask.origin.x.0 - offset.x) / factor),
                    Pixels((mask.origin.y.0 - offset.y) / factor),
                ),
                size: mask.size.map(|length| Pixels(length.0 / factor)),
            },
        });
        let outer = std::mem::replace(&mut self.fast_scaled, true);
        let result = f(self);
        self.fast_scaled = outer;
        self.content_mask_stack.pop();
        self.next_frame.scene.fast_scale = around;
        result
    }
}
