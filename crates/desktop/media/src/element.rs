//! The element that shows an image from its workspace's [`super::ImageCache`.

use domain::ImageRef;
use gpui::prelude::*;
use gpui::{
    AnyElement, App, Div, IntoElement, ParentElement, Pixels, RenderOnce, Size, Styled, Window,
    canvas, div, img, px, size,
};
use settings::GifAutoplay;
use std::cell::RefCell;
use std::rc::Rc;
use std::time::Duration;

use super::anim::{Animation, should_play};
use super::cache::{ImageState, fill_min_width};
use super::caches::{with_image_cache, with_wake_grid};

/// An image fit into a `max_w` x `max_h` box, loaded through the cache of the
/// workspace its window shows. Without one (tests, early startup) it falls
/// back to its alt text.
#[derive(IntoElement)]
pub struct MediaImage {
    src: ImageRef,
    alt: String,
    max: (f32, f32),
    fixed: bool,
    /// Fill `max`, cropping the overflow (`MediaImage::cover`).
    cover: bool,
    /// Fill the width of `max`, at most this high (`MediaImage::fill_width`).
    fill: Option<f32>,
    /// `None` follows `gifs.autoplay_in_messages`.
    autoplay: Option<GifAutoplay>,
    /// Paint strength, for a dimmed (pending) row. An image ignores the text
    /// colour, so main's group opacity becomes element opacity on this leaf.
    strength: f32,
}

impl MediaImage {
    pub fn new(src: ImageRef, alt: impl Into<String>) -> Self {
        Self {
            src,
            alt: alt.into(),
            max: (
                themes::metrics::LAYOUT_MEDIA_WIDTH.as_f32(),
                themes::metrics::LAYOUT_MEDIA_HEIGHT.as_f32(),
            ),
            fixed: false,
            cover: false,
            fill: None,
            autoplay: None,
            strength: 1.0,
        }
    }

    /// Fit within a box of this logical size.
    pub fn max_size(mut self, w: f32, h: f32) -> Self {
        self.max = (w, h);
        self
    }

    /// Always occupy exactly the box (custom emoji, avatars).
    pub fn fixed(mut self) -> Self {
        self.fixed = true;
        self
    }

    /// Fill the box, cropping the overflow instead of fitting inside it (the
    /// GIF grid, whose tiles are their item's shape with the height capped).
    pub fn cover(mut self) -> Self {
        self.cover = true;
        self
    }

    /// Fill the width of the `max_size` box (less when the parent is
    /// narrower), keeping the aspect: at most `max_h` high, the bottom cropped
    /// and the corners rounded. A picture with fewer pixels than the box is
    /// wide is not stretched; it fits inside the box instead.
    pub fn fill_width(mut self, max_h: f32) -> Self {
        self.fill = Some(max_h);
        self
    }

    /// Paint at `strength`: a leaf, so opacity multiplies each picture once
    /// and dims a pending row the way main's group opacity did.
    pub fn dimmed(mut self, strength: f32) -> Self {
        self.strength = strength;
        self
    }

    pub fn autoplay(mut self, mode: GifAutoplay) -> Self {
        self.autoplay = Some(mode);
        self
    }

    /// The image this element shows.
    pub fn source(&self) -> &ImageRef {
        &self.src
    }

    /// The autoplay override this image was built with (a test hook for the
    /// picker's focused tile).
    pub fn autoplay_mode(&self) -> Option<GifAutoplay> {
        self.autoplay
    }

    fn alt_text(&self, cx: &App) -> String {
        t!(cx, "media-image-placeholder", alt = self.alt.to_string()).into_owned()
    }

    /// The box before the picture loads (or when it fails): `text` is the alt
    /// text. It keeps the row's colour, which is already dimmed for a pending
    /// row, so it takes no element opacity of its own.
    fn placeholder(&self, text: Option<String>) -> Div {
        let (w, h) = if self.fixed {
            self.max
        } else {
            (
                self.max
                    .0
                    .min(themes::metrics::LAYOUT_MEDIA_PLACEHOLDER_WIDTH.as_f32()),
                self.max
                    .1
                    .min(themes::metrics::LAYOUT_MEDIA_PLACEHOLDER_HEIGHT.as_f32()),
            )
        };
        div()
            .w(px(w))
            .h(px(h))
            .text_size(themes::metrics::text_xs())
            .overflow_hidden()
            .children(text)
    }
}

fn fit_logical(w: f32, h: f32, mw: f32, mh: f32) -> (f32, f32) {
    let s = (mw / w).min(mh / h).min(1.0);
    (w * s, h * s)
}

impl RenderOnce for MediaImage {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let scale = window.scale_factor();
        // A filled preview decodes its top, to the box's width: a tall page
        // fit whole would come out narrow. Twice the height cap leaves rows
        // for a parent down to half the box's width, and bounds the decoded
        // pixels to `max.0` x `2 * cap` at the display's scale.
        let filled = self.fill.is_some();
        let boxed = size(
            px(self.max.0),
            px(self.fill.map_or(self.max.1, |c| c * 2.0)),
        );
        let win = Some(window.window_handle().window_id());
        let Some(state) = with_image_cache(win, cx, |c, cx| {
            if filled {
                c.get_fill(&self.src, boxed, scale, cx)
            } else {
                c.get(&self.src, boxed, scale, cx)
            }
        }) else {
            return self.placeholder(Some(self.alt_text(cx))).into_any_element();
        };
        match state {
            ImageState::Loading => self.placeholder(None).into_any_element(),
            ImageState::Failed => self.placeholder(Some(self.alt_text(cx))).into_any_element(),
            ImageState::Ready(image) => {
                let s = image.size(0);
                let (iw, ih) = (s.width.0 as f32 / scale, s.height.0 as f32 / scale);
                // The decode keeps a source at least this wide at least that
                // wide, so this judges the source, not the shrunk image.
                if let Some(cap) = self.fill
                    && s.width.0 as u32 >= fill_min_width(px(self.max.0), scale)
                {
                    let mode = self.autoplay.unwrap_or_else(|| autoplay_setting(cx));
                    let anim = animation_of(win, cx, &self.src, boxed, scale, mode, true);
                    let picture = match anim {
                        Some(anim) => animation_canvas_in(anim, mode, (iw, ih), Place::Top),
                        None => top_canvas(image, (iw, ih)),
                    };
                    return div()
                        .debug_selector(|| "media-fill".into())
                        .relative()
                        .w(px(self.max.0))
                        .max_w_full()
                        // The height follows the width the parent leaves, which
                        // only layout knows.
                        .child(div().w_full().aspect_ratio(iw / ih).max_h(px(cap)))
                        .child(
                            picture
                                .absolute()
                                .top_0()
                                .left_0()
                                .size_full()
                                .when(self.strength < 1.0, |c| c.opacity(self.strength)),
                        )
                        .into_any_element();
                }
                let max_h = self.fill.unwrap_or(self.max.1);
                let (w, h) = if self.fixed || self.cover {
                    self.max
                } else {
                    fit_logical(iw, ih, self.max.0, max_h)
                };
                let cover = self.cover;
                let mode = self.autoplay.unwrap_or_else(|| autoplay_setting(cx));
                let anim = animation_of(win, cx, &self.src, boxed, scale, mode, filled);
                match anim {
                    None => img(image)
                        .debug_selector(|| "media-picture".into())
                        .w(px(w))
                        .h(px(h))
                        .when(cover, |i| i.object_fit(gpui::ObjectFit::Cover))
                        .when(self.strength < 1.0, |i| i.opacity(self.strength))
                        .into_any_element(),
                    Some(anim) => animation_canvas(anim, mode, (iw, ih), cover)
                        .w(px(w))
                        .h(px(h))
                        .when(self.strength < 1.0, |c| c.opacity(self.strength))
                        .into_any_element(),
                }
            }
        }
    }
}

/// A canvas that paints `anim`'s current frame over its bounds and, while
/// `mode` lets it play, advances it and asks for the next redraw. `natural` is
/// the picture's logical size, used by `cover` to crop instead of stretch.
/// The caller sizes the canvas.
pub fn animation_canvas(
    anim: Rc<RefCell<Animation>>,
    mode: GifAutoplay,
    natural: (f32, f32),
    cover: bool,
) -> gpui::Canvas<()> {
    let place = if cover { Place::Cover } else { Place::Stretch };
    animation_canvas_in(anim, mode, natural, place)
}

/// Where a frame goes in its canvas.
#[derive(Clone, Copy)]
enum Place {
    /// Exactly the canvas.
    Stretch,
    /// The widest scale, centred, cropped by the parent's `overflow_hidden`.
    Cover,
    /// The canvas's width from its top, the overflow cut off with rounded
    /// corners.
    Top,
}

/// The visible rectangle and the image's rectangle of a `Place::Top` picture.
fn top_bounds(
    bounds: gpui::Bounds<Pixels>,
    (iw, ih): (f32, f32),
) -> (gpui::Bounds<Pixels>, gpui::Bounds<Pixels>) {
    let w = bounds.size.width;
    let image = gpui::Bounds {
        origin: bounds.origin,
        size: size(w, px(w.as_f32() * ih / iw)),
    };
    (bounds.intersect(&image), image)
}

fn top_canvas(image: std::sync::Arc<gpui::RenderImage>, natural: (f32, f32)) -> gpui::Canvas<()> {
    canvas(
        |_, _, _| (),
        move |bounds, _, window, _| {
            let (visible, draw) = top_bounds(bounds, natural);
            let corners = gpui::Corners::all(themes::metrics::radius_sm());
            let _ = window.paint_image(visible, draw, corners, image, 0, false);
        },
    )
}

fn animation_canvas_in(
    anim: Rc<RefCell<Animation>>,
    mode: GifAutoplay,
    natural: (f32, f32),
    place: Place,
) -> gpui::Canvas<()> {
    let (iw, ih) = natural;
    canvas(
        |_, _, _| (),
        move |bounds, _, window, cx| {
            let hovered = bounds.contains(&window.mouse_position());
            let play = should_play(mode, true, window.is_window_active(), hovered);
            let next = anim.borrow_mut().tick(cx.background_executor().now(), play);
            let frame = anim.borrow().current();
            let (bw, bh) = (bounds.size.width.as_f32(), bounds.size.height.as_f32());
            let (visible, draw, corners) = match place {
                Place::Stretch => (bounds, bounds, Default::default()),
                Place::Cover => {
                    let k = (bw / iw).max(bh / ih);
                    let (dw, dh) = (iw * k, ih * k);
                    let draw = gpui::Bounds {
                        origin: bounds.origin
                            + gpui::point(px((bw - dw) / 2.0), px((bh - dh) / 2.0)),
                        size: size(px(dw), px(dh)),
                    };
                    (draw, draw, Default::default())
                }
                Place::Top => {
                    let (visible, draw) = top_bounds(bounds, natural);
                    let corners = gpui::Corners::all(themes::metrics::radius_sm());
                    (visible, draw, corners)
                }
            };
            let _ = window.paint_image(visible, draw, corners, frame, 0, false);
            if let Some(d) = next {
                // Wake only for the next frame while painted.
                wake_after(cx, d);
            }
        },
    )
}

/// `gifs.autoplay_in_messages`, or `visible` before settings exist.
pub fn autoplay_setting(cx: &App) -> GifAutoplay {
    cx.try_global::<settings::SettingsStore>()
        .map_or(GifAutoplay::Visible, |s| {
            s.current().gifs.autoplay_in_messages
        })
}

/// Time comes from gpui's executor clock (fake in tests), never the wall clock.
///
/// Redraws the windows after `d`, sharing one pending timer between every
/// animation on screen: a later request while an earlier timer is armed adds
/// nothing, and the redraw repaints (and re-requests) all of them.
///
/// Wake-ups land on a shared 100 ms grid, so animations with different frame
/// times redraw together and the window never redraws more than 10 times a
/// second for them, however many play. Every tick re-lays out the window, so
/// the cap (not the GIF's own frame time) bounds the CPU cost.
fn wake_after(cx: &mut App, d: Duration) {
    const GRID: Duration = Duration::from_millis(100);
    let now = cx.background_executor().now();
    let Some(epoch) = with_wake_grid(cx, |g| g.grid_epoch(now)) else {
        // No shared grid to join (no workspace's cache is installed): one
        // timer per painted frame, which only this animation's repaint re-arms.
        let d = d.max(GRID);
        cx.spawn(async move |cx| {
            cx.background_executor().timer(d).await;
            cx.update(|cx| cx.refresh_windows());
        })
        .detach();
        return;
    };
    let steps = (now + d).saturating_duration_since(epoch).as_nanos() / GRID.as_nanos() + 1;
    let due = epoch + GRID * steps as u32;
    let d = due.saturating_duration_since(now);
    if !with_wake_grid(cx, |g| g.arm_wake(due)).unwrap_or(false) {
        return;
    }
    cx.spawn(async move |cx| {
        cx.background_executor().timer(d).await;
        cx.update(|cx| {
            if with_wake_grid(cx, |g| g.take_wake(due)).unwrap_or(false) {
                cx.refresh_windows();
            }
        });
    })
    .detach();
}

/// Hook for `RichTextCx::image`.
pub fn image_hook(src: &ImageRef, alt: &str) -> AnyElement {
    MediaImage::new(src.clone(), alt).into_any_element()
}

/// [`image_hook`] for a dimmed (pending) row.
pub fn image_hook_dimmed(src: &ImageRef, alt: &str, strength: f32) -> AnyElement {
    MediaImage::new(src.clone(), alt)
        .dimmed(strength)
        .into_any_element()
}

/// Hook for `RichTextCx::emoji`: `alt` is the shortcode.
pub fn emoji_hook(src: &ImageRef, alt: &str) -> AnyElement {
    MediaImage::new(src.clone(), alt)
        .max_size(
            themes::metrics::SPACE_7.as_f32(),
            themes::metrics::SPACE_7.as_f32(),
        )
        .fixed()
        .into_any_element()
}

/// [`emoji_hook`] for a dimmed (pending) row.
pub fn emoji_hook_dimmed(src: &ImageRef, alt: &str, strength: f32) -> AnyElement {
    MediaImage::new(src.clone(), alt)
        .max_size(
            themes::metrics::SPACE_7.as_f32(),
            themes::metrics::SPACE_7.as_f32(),
        )
        .fixed()
        .dimmed(strength)
        .into_any_element()
}

/// The animation to drive for `src`, or `None` when it must stay on its first
/// frame: autoplay is off or the app runs with frozen motion.
pub fn animation_for(
    window: Option<gpui::WindowId>,
    cx: &mut App,
    src: &ImageRef,
    boxed: Size<Pixels>,
    scale: f32,
    autoplay: GifAutoplay,
) -> Option<Rc<RefCell<Animation>>> {
    animation_of(window, cx, src, boxed, scale, autoplay, false)
}

fn animation_of(
    window: Option<gpui::WindowId>,
    cx: &mut App,
    src: &ImageRef,
    boxed: Size<Pixels>,
    scale: f32,
    autoplay: GifAutoplay,
    fill: bool,
) -> Option<Rc<RefCell<Animation>>> {
    if autoplay == GifAutoplay::Never || crate::clock::motion(cx) == crate::clock::Motion::Frozen {
        return None;
    }
    with_image_cache(window, cx, |c, _| {
        if fill {
            c.animation_fill(src, boxed, scale)
        } else {
            c.animation(src, boxed, scale)
        }
    })
    .flatten()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn placeholder(strength: f32) -> Div {
        MediaImage::new(ImageRef::Web("https://example.test/x.png".into()), "x")
            .dimmed(strength)
            .placeholder(Some("x".into()))
    }

    /// A pending row's inherited text colour is already faded: an element
    /// opacity here would fade the placeholder's alt text a second time.
    #[test]
    fn a_dimmed_placeholders_alt_text_is_not_faded_twice() {
        assert_eq!(placeholder(0.5).style().opacity, None);
        assert_eq!(placeholder(1.0).style().opacity, None);
    }
}
