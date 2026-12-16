//! The pictures plugins made themselves (`ui.set-image`), kept in memory per
//! view and drawn by an `image` node whose `src` is `view:<key>`.
//!
//! The bytes are decoded once, before they get here (`media::plugin_image`);
//! this registry only holds the finished [`RenderImage`]s. It is bounded: at
//! most [`MAX_VIEWS`] views and [`MAX_TOTAL_BYTES`] of pixels, the oldest
//! view goes first. A view's pictures are freed (atlas sprites too) when the
//! view closes, when its plugin goes, or when a key is replaced.

use std::collections::{HashMap, VecDeque};
use std::sync::Arc;

use gpui::{App, Global, RenderImage};

/// Views that hold pictures at once.
pub const MAX_VIEWS: usize = 32;
/// Pixels held across all views (BGRA bytes).
pub const MAX_TOTAL_BYTES: usize = 64 * 1024 * 1024;

/// One decoded picture.
#[derive(Clone)]
pub struct PluginPicture {
    pub image: Arc<RenderImage>,
    pub width: u32,
    pub height: u32,
    /// Size of the pixels, for the registry's budget.
    pub bytes: usize,
}

#[derive(Default)]
struct Registry {
    views: HashMap<String, HashMap<String, PluginPicture>>,
    /// View ids, oldest first.
    order: VecDeque<String>,
    total: usize,
}

impl Global for Registry {}

impl Registry {
    fn drop_view(&mut self, view: &str) -> Vec<Arc<RenderImage>> {
        self.order.retain(|v| v != view);
        match self.views.remove(view) {
            Some(pictures) => pictures
                .into_values()
                .map(|p| {
                    self.total = self.total.saturating_sub(p.bytes);
                    p.image
                })
                .collect(),
            None => Vec::new(),
        }
    }
}

fn registry(cx: &mut App) -> &mut Registry {
    if !cx.has_global::<Registry>() {
        cx.set_global(Registry::default());
    }
    cx.global_mut::<Registry>()
}

fn free(cx: &mut App, images: Vec<Arc<RenderImage>>) {
    for image in images {
        cx.drop_image(image, None);
    }
}

/// Keeps `picture` as `key` of `view`, replacing the one there, and evicts
/// the oldest views while over budget.
pub fn set(cx: &mut App, view: &str, key: &str, picture: PluginPicture) {
    let reg = registry(cx);
    let mut gone = Vec::new();
    if !reg.views.contains_key(view) {
        reg.order.push_back(view.to_owned());
    }
    reg.total += picture.bytes;
    if let Some(old) = reg
        .views
        .entry(view.to_owned())
        .or_default()
        .insert(key.to_owned(), picture)
    {
        reg.total = reg.total.saturating_sub(old.bytes);
        gone.push(old.image);
    }
    while (reg.order.len() > MAX_VIEWS || reg.total > MAX_TOTAL_BYTES) && reg.order.len() > 1 {
        let Some(oldest) = reg.order.front().cloned() else {
            break;
        };
        if oldest == view {
            // Never evict the view being written: take the next one.
            reg.order.rotate_left(1);
            continue;
        }
        gone.extend(reg.drop_view(&oldest));
    }
    free(cx, gone);
}

/// The picture `key` of `view`, if set.
pub fn get(cx: &App, view: &str, key: &str) -> Option<PluginPicture> {
    cx.try_global::<Registry>()?
        .views
        .get(view)?
        .get(key)
        .cloned()
}

/// Frees every picture of `view`.
pub fn forget(cx: &mut App, view: &str) {
    if !cx.has_global::<Registry>() {
        return;
    }
    let gone = registry(cx).drop_view(view);
    free(cx, gone);
}

/// Frees every picture of the views of `plugin` (view ids are
/// `<plugin>:<n>`).
pub fn forget_plugin(cx: &mut App, plugin: &str) {
    if !cx.has_global::<Registry>() {
        return;
    }
    let prefix = format!("{plugin}:");
    let reg = registry(cx);
    let views: Vec<String> = reg
        .views
        .keys()
        .filter(|v| v.starts_with(&prefix))
        .cloned()
        .collect();
    let mut gone = Vec::new();
    for view in views {
        gone.extend(reg.drop_view(&view));
    }
    free(cx, gone);
}

/// How many views hold pictures (for tests and diagnostics).
pub fn view_count(cx: &App) -> usize {
    cx.try_global::<Registry>().map_or(0, |r| r.views.len())
}

/// The box a picture of `natural` pixels is drawn in: its own size, within
/// the media box, in layout pixels. A set `width` or `height` of the node wins
/// for that side.
pub fn picture_size(
    width: Option<u32>,
    height: Option<u32>,
    natural: (u32, u32),
    max: (f32, f32),
    min: f32,
) -> (f32, f32) {
    let (nw, nh) = (natural.0.max(1) as f32, natural.1.max(1) as f32);
    let clamp = |v: f32, hi: f32| v.clamp(min, hi);
    match (width, height) {
        (Some(w), Some(h)) => (clamp(w as f32, max.0), clamp(h as f32, max.1)),
        (Some(w), None) => {
            let w = clamp(w as f32, max.0);
            (w, clamp(w * nh / nw, max.1))
        }
        (None, Some(h)) => {
            let h = clamp(h as f32, max.1);
            (clamp(h * nw / nh, max.0), h)
        }
        (None, None) => {
            let scale = (max.0 / nw).min(max.1 / nh).min(1.0);
            (clamp(nw * scale, max.0), clamp(nh * scale, max.1))
        }
    }
}
