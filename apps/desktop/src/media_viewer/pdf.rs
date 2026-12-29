//! The PDF side of the viewer: all pages in one column, drawn as they come
//! into view (one at a time, off the main thread), with zoom, keyboard
//! scrolling, text selection and copy, and links that open in the browser on
//! a click. Pages are kept within [`PDF_CACHE_BYTES`].

use std::collections::{HashMap, HashSet};
use std::rc::Rc;

use ::media::MediaError;
use ::media::pdf::{
    PDF_CACHE_BYTES, PDF_MAX_BYTES, PageCache, PdfDoc, PdfError, PdfGlyph, PdfLayout, PdfLink,
    PdfPoint, selected_text, selection_range,
};
use components::controls::on_activate_app;
use domain::{FileId, FileKind, ImageRef};
use gpui::{
    AnyElement, App, Context, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, Pixels,
    Point, RenderImage, ScrollEvent, Task, Window, div, img, prelude::*, px,
};
use themes::ActiveTheme as _;
use themes::metrics as m;

use super::MediaViewer;

/// Pixels an arrow key scrolls.
const LINE_STEP: f32 = 40.0;
const ZOOM_STEP: f32 = 1.25;
const ZOOM_MIN: f32 = 0.25;
const ZOOM_MAX: f32 = 5.0;
/// A press that moves no further than this is a click, not a selection.
const CLICK_SLOP: f32 = 4.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PdfFailure {
    Encrypted,
    TooLarge,
    Broken,
}

enum Load {
    Loading(#[allow(dead_code)] Task<()>),
    Ready(PdfDoc),
    Failed(PdfFailure),
}

struct PageInfo {
    text: Rc<[PdfGlyph]>,
    links: Rc<[PdfLink]>,
}

pub(super) struct PdfView {
    file: FileId,
    load: Load,
    scroll: (f32, f32),
    /// Pixels per point; `None` fits the widest page to the window.
    zoom: Option<f32>,
    cache: PageCache,
    info: HashMap<usize, PageInfo>,
    drawing: Option<Task<()>>,
    broken: HashSet<usize>,
    selection: Option<(PdfPoint, PdfPoint)>,
    /// Where the mouse went down, while it is held.
    press: Option<(Point<Pixels>, PdfPoint)>,
    stage: (f32, f32),
}

impl PdfView {
    fn doc(&self) -> Option<&PdfDoc> {
        match &self.load {
            Load::Ready(d) => Some(d),
            _ => None,
        }
    }

    fn scale(&self, doc: &PdfDoc) -> f32 {
        let widest = doc.page_sizes().iter().fold(1.0f32, |a, s| a.max(s.0));
        let fit = (self.stage.0 - 2.0 * m::SPACE_8.as_f32()).max(1.0) / widest;
        self.zoom.unwrap_or(fit).clamp(ZOOM_MIN, ZOOM_MAX)
    }

    fn layout(&self, doc: &PdfDoc) -> PdfLayout {
        PdfLayout::new(doc.page_sizes(), self.scale(doc), m::SPACE_5.as_f32())
    }

    fn clamp(&mut self) {
        let Some(doc) = self.doc() else { return };
        let l = self.layout(doc);
        let max_x = (l.width() + 2.0 * m::SPACE_8.as_f32() - self.stage.0).max(0.0);
        let max_y = (l.height() - self.stage.1).max(0.0);
        self.scroll = (
            self.scroll.0.clamp(0.0, max_x),
            self.scroll.1.clamp(0.0, max_y),
        );
    }

    /// Left edge of a page `width` pixels wide, in the stage.
    fn left(&self, l: &PdfLayout, width: f32) -> f32 {
        let pad = m::SPACE_8.as_f32();
        let column = l.width().max(self.stage.0 - 2.0 * pad);
        pad + (column - width) / 2.0 - self.scroll.0
    }

    /// The page point under the window position `at`: on the page there, or
    /// the nearest one.
    fn point_at(&self, at: Point<Pixels>) -> Option<PdfPoint> {
        let doc = self.doc()?;
        let l = self.layout(doc);
        let scale = self.scale(doc);
        let y = at.y.as_f32() - super::header_height().as_f32() + self.scroll.1;
        let page = l.current(y, 0.0);
        let x = at.x.as_f32() - self.left(&l, l.page_size(page).0);
        Some(PdfPoint {
            page,
            x: x / scale,
            y: (y - l.page_top(page)) / scale,
        })
    }
}

fn release(images: Vec<std::sync::Arc<RenderImage>>, cx: &mut App) {
    for i in images {
        cx.drop_image(i, None);
    }
}

impl MediaViewer {
    /// Drops the open PDF, releasing its drawn pages.
    pub(super) fn close_pdf(&mut self, cx: &mut App) {
        if let Some(mut v) = self.pdf.take() {
            release(v.cache.clear(), cx);
        }
    }

    /// Opens the current file when it is a PDF not open yet.
    pub(super) fn load_pdf(&mut self, cx: &mut Context<Self>) {
        let file = self
            .gallery
            .current()
            .map(|it| it.file.clone())
            .filter(|f| f.kind == FileKind::Pdf && f.download.is_some());
        let Some(file) = file else {
            return self.close_pdf(cx);
        };
        if self.pdf.as_ref().is_some_and(|p| p.file == file.id) {
            return;
        }
        self.close_pdf(cx);
        let Some(url) = file.download.clone() else {
            return;
        };
        let load = if file.size > PDF_MAX_BYTES {
            Load::Failed(PdfFailure::TooLarge)
        } else {
            let fetch = self
                .images
                .fetcher()
                .fetch(&ImageRef::Provider(url), PDF_MAX_BYTES);
            let id = file.id.clone();
            Load::Loading(cx.spawn(async move |this, cx| {
                let opened = match fetch.await {
                    Ok(bytes) => cx
                        .background_executor()
                        .spawn(async move { PdfDoc::open(bytes) })
                        .await
                        .map_err(|e| match e {
                            PdfError::Encrypted => PdfFailure::Encrypted,
                            PdfError::Invalid => PdfFailure::Broken,
                        }),
                    Err(MediaError::TooLarge) => Err(PdfFailure::TooLarge),
                    Err(e) => {
                        crate::log::warn(&format!("could not load a PDF: {}", e.kind()));
                        Err(PdfFailure::Broken)
                    }
                };
                let _ = this.update(cx, |v, cx| {
                    if let Some(p) = v.pdf.as_mut().filter(|p| p.file == id) {
                        p.load = match opened {
                            Ok(doc) => Load::Ready(doc),
                            Err(e) => Load::Failed(e),
                        };
                        cx.notify();
                    }
                });
            }))
        };
        self.pdf = Some(PdfView {
            file: file.id,
            load,
            scroll: (0.0, 0.0),
            zoom: None,
            cache: PageCache::new(PDF_CACHE_BYTES),
            info: HashMap::new(),
            drawing: None,
            broken: HashSet::new(),
            selection: None,
            press: None,
            stage: (1.0, 1.0),
        });
    }

    /// Why the open PDF cannot be shown.
    pub fn pdf_failure(&self) -> Option<PdfFailure> {
        match self.pdf.as_ref()?.load {
            Load::Failed(e) => Some(e),
            _ => None,
        }
    }

    /// The page in the middle of the view (from 1) and the page count.
    pub fn pdf_position(&self) -> Option<(usize, usize)> {
        let v = self.pdf.as_ref()?;
        let doc = v.doc()?;
        let l = v.layout(doc);
        Some((l.current(v.scroll.1, v.stage.1) + 1, doc.page_count()))
    }

    /// The zoom in percent of the page's own size.
    pub(super) fn pdf_percent(&self) -> Option<u32> {
        let v = self.pdf.as_ref()?;
        Some((v.scale(v.doc()?) * 100.0).round() as u32)
    }

    /// Bytes of drawn pages held.
    pub fn pdf_cache_bytes(&self) -> usize {
        self.pdf.as_ref().map_or(0, |p| p.cache.bytes())
    }

    pub(super) fn pdf_ready(&self) -> bool {
        self.pdf.as_ref().is_some_and(|p| p.doc().is_some())
    }

    pub(super) fn pdf_has_selection(&self) -> bool {
        self.pdf.as_ref().is_some_and(|p| p.selection.is_some())
    }

    /// Sets the zoom to `f(current)` pixels per point (`None` fits the width),
    /// keeping the same place in the document.
    pub(super) fn pdf_zoom(&mut self, f: impl FnOnce(f32) -> Option<f32>, cx: &mut Context<Self>) {
        let Some(v) = self.pdf.as_mut() else { return };
        let Some(doc) = v.doc().cloned() else { return };
        let before = v.scale(&doc);
        v.zoom = f(before).map(|z| z.clamp(ZOOM_MIN, ZOOM_MAX));
        let ratio = v.scale(&doc) / before;
        v.scroll = (v.scroll.0 * ratio, v.scroll.1 * ratio);
        v.clamp();
        cx.notify();
    }

    pub(super) fn pdf_zoom_in(&mut self, cx: &mut Context<Self>) {
        self.pdf_zoom(|z| Some(z * ZOOM_STEP), cx);
    }

    pub(super) fn pdf_zoom_out(&mut self, cx: &mut Context<Self>) {
        self.pdf_zoom(|z| Some(z / ZOOM_STEP), cx);
    }

    fn pdf_scroll_by(&mut self, dx: f32, dy: f32, cx: &mut Context<Self>) {
        let Some(v) = self.pdf.as_mut() else { return };
        v.scroll = (v.scroll.0 + dx, v.scroll.1 + dy);
        v.clamp();
        cx.notify();
    }

    /// Selects the text of every page.
    pub(super) fn pdf_select_all(&mut self, cx: &mut Context<Self>) {
        let Some(v) = self.pdf.as_mut() else { return };
        let Some(last) = v.doc().map(|d| d.page_count().saturating_sub(1)) else {
            return;
        };
        v.selection = Some((PdfPoint::START, PdfPoint::end_of(last)));
        cx.notify();
    }

    /// Scrolling keys; returns whether `key` was one.
    pub(super) fn pdf_key(&mut self, key: &str, shift: bool, cx: &mut Context<Self>) -> bool {
        let Some(v) = self.pdf.as_ref().filter(|p| p.doc().is_some()) else {
            return false;
        };
        let screen = (v.stage.1 - LINE_STEP).max(LINE_STEP);
        let (dx, dy) = match key {
            "up" => (0.0, -LINE_STEP),
            "down" => (0.0, LINE_STEP),
            "left" if shift || self.gallery.len() <= 1 => (-LINE_STEP, 0.0),
            "right" if shift || self.gallery.len() <= 1 => (LINE_STEP, 0.0),
            "pageup" => (0.0, -screen),
            "pagedown" => (0.0, screen),
            "space" => (0.0, if shift { -screen } else { screen }),
            "home" => (0.0, -f32::MAX),
            "end" => (0.0, f32::MAX),
            _ => return false,
        };
        self.pdf_scroll_by(dx, dy, cx);
        true
    }

    /// Copies the selected text.
    pub(super) fn pdf_copy(&mut self, cx: &mut Context<Self>) {
        let Some(v) = self.pdf.as_ref() else { return };
        let (Some(doc), Some((a, b))) = (v.doc().cloned(), v.selection) else {
            return;
        };
        // The file copied, not whatever is on screen when the text is read.
        let key = self.copy_key.clone();
        cx.spawn(async move |this, cx| {
            let text = cx
                .background_executor()
                .spawn(async move { selected_text(|p| doc.text(p), a, b) })
                .await;
            let _ = this.update(cx, |_, cx| {
                components::copy_feedback::copy(key, gpui::ClipboardItem::new_string(text), cx);
            });
        })
        .detach();
    }

    /// Draws the next page in view that is not drawn at this size.
    fn draw_next(&mut self, device: f32, cx: &mut Context<Self>) {
        let Some(v) = self.pdf.as_mut() else { return };
        if v.drawing.is_some() {
            return;
        }
        let Some(doc) = v.doc().cloned() else { return };
        let scale = v.scale(&doc) * device;
        let visible = v.layout(&doc).visible(v.scroll.1, v.stage.1);
        for page in visible.clone() {
            v.cache.touch(page, scale);
        }
        let Some(page) = visible
            .clone()
            .find(|&p| v.cache.get(p, scale).is_none() && !v.broken.contains(&p))
        else {
            return;
        };
        let id = v.file.clone();
        v.drawing = Some(cx.spawn(async move |this, cx| {
            let (image, text, links) = cx
                .background_executor()
                .spawn(async move { (doc.render(page, scale), doc.text(page), doc.links(page)) })
                .await;
            let _ = this.update(cx, |viewer, cx| {
                let Some(v) = viewer.pdf.as_mut().filter(|p| p.file == id) else {
                    return;
                };
                v.drawing = None;
                match image {
                    Some(image) => {
                        release(v.cache.insert(page, scale, image), cx);
                        v.info.insert(
                            page,
                            PageInfo {
                                text: text.into(),
                                links: links.into(),
                            },
                        );
                        let cache = &v.cache;
                        v.info.retain(|p, _| cache.any(*p).is_some());
                    }
                    None => {
                        v.broken.insert(page);
                    }
                }
                cx.notify();
            });
        }));
    }

    /// The pages in view, `None` while the current file is no open PDF.
    pub(super) fn pdf_element(
        &mut self,
        stage: (f32, f32),
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let v = self.pdf.as_mut()?;
        v.stage = stage;
        v.doc()?;
        v.clamp();
        self.draw_next(window.scale_factor(), cx);
        let v = self.pdf.as_ref()?;
        let doc = v.doc()?;
        let l = v.layout(doc);
        let scale = v.scale(doc);
        let colors = *cx.theme().colors();
        let tokens = themes::parla_tokens(cx.theme());
        let highlight = tokens.viewer_paper_selection;
        let paper = tokens.viewer_nav_bg;
        let mut on_paper = colors;
        // The ring gap sits on the rendered page, which is opaque paper white.
        on_paper.background = tokens.viewer_paper;
        on_paper.border_focused = tokens.viewer_paper_focus;
        let l10n = i18n::gpui::localizer(cx);

        let mut pages = Vec::new();
        for page in l.visible(v.scroll.1, v.stage.1) {
            let (w, h) = l.page_size(page);
            let mut el = div()
                .debug_selector(move || format!("media-viewer-pdf-page-{page}"))
                .absolute()
                // design: allow page geometry from the document and the scroll offset
                .left(px(v.left(&l, w)))
                .top(px(l.page_top(page) - v.scroll.1))
                .w(px(w))
                .h(px(h))
                .bg(paper)
                .shadow(components::controls::shadow(
                    components::controls::Shadow::Xl2,
                ))
                .children(v.cache.any(page).map(|i| img(i).size_full()))
                .when(v.broken.contains(&page), |d| {
                    d.flex()
                        .items_center()
                        .justify_center()
                        .text_size(m::font_size_sm())
                        .text_color(tokens.viewer_muted)
                        .child(t!(l10n, "media-viewer-pdf-page-failed").into_owned())
                });
            if let Some(info) = v.info.get(&page) {
                if let Some((a, b)) = v.selection {
                    for g in &info.text[selection_range(&info.text, page, a, b)] {
                        el = el.child(
                            div()
                                .absolute()
                                // design: allow glyph boxes from the document
                                .left(px(g.rect.x0 * scale))
                                .top(px(g.rect.y0 * scale))
                                .w(px((g.rect.x1 - g.rect.x0) * scale))
                                .h(px((g.rect.y1 - g.rect.y0) * scale))
                                .bg(highlight),
                        );
                    }
                }
                for (i, link) in info.links.iter().enumerate() {
                    let url = link.url.clone();
                    let r = components::controls::ring(&on_paper);
                    el = el.child(on_activate_app(
                        div()
                            .id(("media-viewer-pdf-link", page * 10_000 + i))
                            .debug_selector(move || format!("media-viewer-pdf-link-{page}-{i}"))
                            .absolute()
                            // design: allow link boxes from the document
                            .left(px(link.rect.x0 * scale))
                            .top(px(link.rect.y0 * scale))
                            .w(px((link.rect.x1 - link.rect.x0) * scale))
                            .h(px((link.rect.y1 - link.rect.y0) * scale))
                            .cursor_pointer()
                            .role(gpui::Role::Link)
                            .aria_label(url.clone())
                            .tab_stop(true)
                            .focusable()
                            .focus_visible(move |s| s.shadow(r.clone()))
                            .tooltip(components::reactions::tooltip_shared(url.clone().into())),
                        move |_, cx| cx.open_url(&url),
                    ));
                }
            }
            pages.push(el);
        }

        Some(
            div()
                .id("media-viewer-pdf")
                .debug_selector(|| "media-viewer-pdf".into())
                .absolute()
                .size_full()
                .cursor_text()
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|viewer, ev: &MouseDownEvent, _, cx| {
                        let Some(v) = viewer.pdf.as_mut() else { return };
                        v.press = v.point_at(ev.position).map(|p| (ev.position, p));
                        v.selection = None;
                        cx.notify();
                    }),
                )
                .on_mouse_move(cx.listener(|viewer, ev: &MouseMoveEvent, _, cx| {
                    let Some(v) = viewer.pdf.as_mut() else { return };
                    let Some((from, a)) = v.press else { return };
                    if ev.pressed_button != Some(MouseButton::Left) {
                        v.press = None;
                        return;
                    }
                    let d = ev.position - from;
                    if d.x.as_f32().abs().max(d.y.as_f32().abs()) > CLICK_SLOP {
                        v.selection = v.point_at(ev.position).map(|b| (a, b));
                        cx.notify();
                    }
                }))
                .on_mouse_up(
                    MouseButton::Left,
                    cx.listener(|viewer, _: &MouseUpEvent, _, _| {
                        if let Some(v) = viewer.pdf.as_mut() {
                            v.press = None;
                        }
                    }),
                )
                .on_scroll(cx.listener(|viewer, ev: &ScrollEvent, _, cx| {
                    let d = ev.delta.pixel_delta(m::font_size_md());
                    viewer.pdf_scroll_by(-d.x.as_f32(), -d.y.as_f32(), cx);
                    cx.stop_propagation();
                }))
                .children(pages)
                .into_any_element(),
        )
    }
}
