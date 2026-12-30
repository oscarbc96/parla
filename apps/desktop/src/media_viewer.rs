//! The media viewer window: an image from
//! a conversation, fit to the window, with zoom, pan, previous and next across
//! the images of the conversation's loaded window, Copy, Download, Open in the
//! default app and Open in channel. A PDF shows all its pages ([`pdf`]). One viewer window at a time; clicking another image reuses it with
//! that workspace's fetcher and host. Esc closes it (first leaving full
//! screen), and so do switching workspace and signing out.
//!
//! A video clip opened from its card (Open in viewer, Full screen) plays on
//! here from where it was, larger, with the card's controls and a Full
//! screen toggle for the window ([`MediaViewer::set_clip`]).
//!
//! The window is always dark (the `viewer.*` tokens, the MediaViewer board);
//! only the failed cards follow the theme. Only the current image and
//! its next neighbour stay decoded ([`::media::ViewerCache`]).

mod pdf;

use std::rc::Rc;

pub use pdf::PdfFailure;

use ::media::{ViewerCache, ViewerState, clipboard_image};
use components::clip::{ClipControl, ClipController, ClipHandoff, ClipKey, PlayerFactory};
use components::controls::{ButtonKind, button_frame, icon_button, on_activate_app};
use components::media_viewer::{
    Gallery, ViewState, ViewerItem, ZOOM_IN_ICON, ZOOM_OUT_ICON, source,
};
use components::{Icon, IconName};
use domain::{FileKind, FileRef, MessageId};
use gpui::{
    AnyElement, App, AppContext as _, Bounds, BoxShadow, Context, FocusHandle, Global, IntoElement,
    KeyDownEvent, MouseButton, MouseDownEvent, MouseMoveEvent, Pixels, Point, Render, ScrollEvent,
    SharedString, Subscription, Window, WindowHandle, div, img, prelude::*, px, size,
};
use themes::metrics as m;
use themes::{ActiveTheme as _, ParlaTokens, ThemeColors};

/// The viewer's header: the file's name over its details, and the rule.
pub(crate) fn header_height() -> gpui::Pixels {
    m::ruled_rows(
        m::LAYOUT_MEDIA_VIEWER_HEADER,
        &[m::font_size_sm(), m::font_size_xs()],
        m::border_width_hairline(),
    )
}

/// What the viewer asks of the workspace it was opened from.
pub trait ViewerHost {
    /// Saves the file into the downloads folder.
    fn download(&self, file: &FileRef, cx: &mut App);
    /// Saves the file, then opens it in the system's default app (when allowed).
    fn open_external(&self, file: &FileRef, cx: &mut App);
    /// Shows `message` in the main window.
    fn open_in_channel(&self, _message: &MessageId, _cx: &mut App) {}
    /// Watches the workspace so the viewer drops files whose message was
    /// deleted ([`MediaViewer::prune`]).
    fn watch(&self, _window: &mut Window, _cx: &mut Context<MediaViewer>) -> Option<Subscription> {
        None
    }
    /// The workspace the files belong to: they load through its image cache.
    /// `None`: the active workspace's.
    fn workspace(&self, _cx: &App) -> Option<settings::WorkspaceKey> {
        None
    }
}

/// The file is still in the workspace: its message is loaded with it, or the
/// conversation is not loaded at all (nothing says it went away).
fn still_there(state: &domain::WorkspaceState, it: &ViewerItem) -> bool {
    state.windows.get(&it.message.conversation).is_none_or(|w| {
        w.messages().iter().any(|m| {
            m.id == it.message && m.files.iter().any(|f| f.id == it.file.id && !f.tombstone)
        })
    })
}

impl ViewerHost for gpui::WeakEntity<crate::session::WorkspaceSession> {
    fn download(&self, file: &FileRef, cx: &mut App) {
        let _ = self.update(cx, |s, cx| s.download(file, cx));
    }

    fn open_external(&self, file: &FileRef, cx: &mut App) {
        let _ = self.update(cx, |s, cx| s.download_and_open(file, cx));
    }

    fn open_in_channel(&self, message: &MessageId, cx: &mut App) {
        let id = message.clone();
        if self.update(cx, |s, cx| s.jump_to(id, cx)).is_ok() {
            cx.activate(true);
        }
    }

    fn workspace(&self, cx: &App) -> Option<settings::WorkspaceKey> {
        Some(self.upgrade()?.read(cx).provider.workspace().clone())
    }

    fn watch(&self, window: &mut Window, cx: &mut Context<MediaViewer>) -> Option<Subscription> {
        let session = self.upgrade()?;
        Some(cx.observe_in(&session, window, |v, s, window, cx| {
            let state = &s.read(cx).state;
            let kept: Vec<bool> = v
                .gallery
                .items()
                .iter()
                .map(|it| still_there(state, it))
                .collect();
            let mut i = 0;
            v.prune(
                move |_| {
                    i += 1;
                    kept[i - 1]
                },
                window,
                cx,
            );
        }))
    }
}

/// Thumbnails shown in the footer strip at once (centred on the current one).
const STRIP_MAX: usize = ::media::VIEWER_THUMBS;

pub struct MediaViewer {
    gallery: Gallery,
    /// The video clip playing here, handed over from its card.
    clip: Option<ClipController>,
    /// The clip's seek bar.
    clip_focus: FocusHandle,
    view: ViewState,
    images: ViewerCache,
    host: Rc<dyn ViewerHost>,
    focus: FocusHandle,
    /// Last mouse position of a drag that pans the image.
    drag: Option<Point<Pixels>>,
    /// The key in `components::copy_feedback` of the file on screen.
    copy_key: gpui::SharedString,
    watch: Option<Subscription>,
    pdf: Option<pdf::PdfView>,
}

fn cache(v: &mut MediaViewer) -> &mut ViewerCache {
    &mut v.images
}

fn pair(s: gpui::Size<Pixels>) -> (f32, f32) {
    (s.width.as_f32(), s.height.as_f32())
}

/// The focus ring on the dark surface.
fn ring(t: &ParlaTokens) -> Vec<BoxShadow> {
    components::controls::focus_ring(t.viewer_focus, t.viewer_bg)
}

impl MediaViewer {
    /// A viewer on `gallery`; starts loading the image on screen.
    pub fn new(
        gallery: Gallery,
        images: ViewerCache,
        host: Rc<dyn ViewerHost>,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut v = Self {
            gallery,
            clip: None,
            clip_focus: cx.focus_handle(),
            view: ViewState::default(),
            images,
            host,
            focus: cx.focus_handle(),
            drag: None,
            copy_key: Default::default(),
            watch: None,
            pdf: None,
        };
        v.copy_key = v.shown_key(cx);
        cx.on_release(|v, cx| v.close_pdf(cx)).detach();
        v.load(cx);
        v
    }

    /// Starts watching the host's workspace for deleted messages.
    pub fn watch(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let host = self.host.clone();
        self.watch = host.watch(window, cx);
    }

    fn strip_range(&self) -> std::ops::Range<usize> {
        let count = self.gallery.len();
        if count <= 1 {
            return 0..0;
        }
        let start = self
            .gallery
            .index()
            .saturating_sub(STRIP_MAX / 2)
            .min(count.saturating_sub(STRIP_MAX));
        start..(start + STRIP_MAX).min(count)
    }

    fn thumb_src(f: &FileRef) -> Option<domain::ImageRef> {
        f.best_thumb(m::LAYOUT_MEDIA_VIEWER_THUMB_WIDTH.as_f32() as u32 * 2)
            .map(|r| domain::ImageRef::Provider(r.url.clone()))
    }

    fn load(&mut self, cx: &mut Context<Self>) {
        let wanted = self.gallery.wanted();
        self.images.want(&wanted, cache, cx);
        let thumbs: Vec<_> = self.gallery.items()[self.strip_range()]
            .iter()
            .filter_map(|it| Self::thumb_src(&it.file))
            .collect();
        self.images.want_thumbs(&thumbs, cache, cx);
        self.load_pdf(cx);
    }

    /// Shows another gallery (another image was clicked while open), loaded
    /// through `images` and acting through `host`: those of the workspace the
    /// click came from.
    pub fn set_gallery(
        &mut self,
        gallery: Gallery,
        images: ViewerCache,
        host: Rc<dyn ViewerHost>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.gallery = gallery;
        // Another file: the clip's decoder goes.
        self.clip = None;
        self.close_pdf(cx);
        self.images = images;
        self.host = host;
        self.watch(window, cx);
        self.shown_changed(cx);
    }

    /// Drops the files `keep` refuses (their message was deleted); closes the
    /// window when none is left.
    pub fn prune(
        &mut self,
        keep: impl FnMut(&ViewerItem) -> bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let keep = std::cell::RefCell::new(keep);
        if !self.gallery.retain(|it| (keep.borrow_mut())(it)) {
            return;
        }
        if self.gallery.is_empty() {
            window.remove_window();
            return;
        }
        self.shown_changed(cx);
    }

    fn shown_key(&self, cx: &Context<Self>) -> gpui::SharedString {
        let file = self.gallery.current().map_or("", |it| &*it.file.id.0);
        format!("media-viewer-copy-{}-{file}", cx.entity_id().as_u64()).into()
    }

    fn shown_changed(&mut self, cx: &mut Context<Self>) {
        // The "Copied" mark was about the file shown before.
        components::copy_feedback::clear(&self.copy_key, cx);
        self.copy_key = self.shown_key(cx);
        self.view = ViewState::default();
        self.drag = None;
        self.load(cx);
        cx.notify();
    }

    pub fn gallery(&self) -> &Gallery {
        &self.gallery
    }

    /// Plays the clip `h` describes (the gallery's video file) from where it
    /// was, through a new decoder from `factory`.
    pub fn set_clip(&mut self, h: ClipHandoff, factory: PlayerFactory, cx: &mut Context<Self>) {
        let mut ctl = ClipController::from_handoff(h, factory);
        let this = cx.entity().downgrade();
        ctl.set_on(Rc::new(
            move |control, window: &mut Window, cx: &mut App| {
                this.update(cx, |v, cx| v.clip_control(control, window, cx))
                    .unwrap_or(false)
            },
        ));
        self.clip = Some(ctl);
        cx.notify();
    }

    /// The clip playing here, if any.
    pub fn clip(&self) -> Option<&ClipController> {
        self.clip.as_ref()
    }

    /// Enters or leaves full screen.
    pub fn toggle_full_screen(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        window.toggle_fullscreen();
        cx.notify();
    }

    /// Runs a control of the clip; returns whether it applied.
    fn clip_control(
        &mut self,
        control: ClipControl,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(ctl) = self.clip.as_mut() else {
            return false;
        };
        let applied = match control {
            ClipControl::PlayPause | ClipControl::Key(ClipKey::PlayPause) => {
                ctl.click();
                true
            }
            ClipControl::Key(k) => ctl.key(k),
            // Only loaded captions come along, so a toggle fetches nothing.
            ClipControl::Captions => {
                ctl.toggle_captions();
                true
            }
            ClipControl::FullScreen => {
                self.toggle_full_screen(window, cx);
                true
            }
            ClipControl::OpenInViewer => false,
            c => ctl.adjust(c),
        };
        if applied {
            cx.notify();
        }
        applied
    }

    pub fn view_state(&self) -> ViewState {
        self.view
    }

    pub fn images(&self) -> &ViewerCache {
        &self.images
    }

    /// Puts a decoded image on screen (visual tests).
    #[doc(hidden)]
    pub fn images_mut(&mut self) -> &mut ViewerCache {
        &mut self.images
    }

    pub fn focus(&self, window: &mut Window, cx: &mut App) {
        window.focus(&self.focus, cx);
    }

    pub fn next(&mut self, cx: &mut Context<Self>) {
        if self.gallery.step_next() {
            self.shown_changed(cx);
        }
    }

    pub fn prev(&mut self, cx: &mut Context<Self>) {
        if self.gallery.step_prev() {
            self.shown_changed(cx);
        }
    }

    fn select(&mut self, i: usize, cx: &mut Context<Self>) {
        if self.gallery.select(i) {
            self.shown_changed(cx);
        }
    }

    /// Natural size of the image on screen, once decoded.
    fn natural(&self) -> Option<(f32, f32)> {
        let src = source(&self.gallery.current()?.file)?;
        match self.images.state(&src)? {
            ViewerState::Ready(i) => Some((i.natural.0 as f32, i.natural.1 as f32)),
            _ => None,
        }
    }

    /// The margin kept around the image on each side: clear of the previous
    /// and next buttons left and right, a gap above and below (the board's
    /// centred image with room around it).
    fn stage_inset() -> (f32, f32) {
        (
            (m::SPACE_8 * 2.0 + m::LAYOUT_MEDIA_VIEWER_NAV).as_f32(),
            m::SPACE_8.as_f32(),
        )
    }

    /// The area the image fits and pans in: the window less header, footer
    /// and the [`Self::stage_inset`] margins.
    fn stage(window: &Window) -> (f32, f32) {
        let s = pair(window.viewport_size());
        let (ix, iy) = Self::stage_inset();
        (
            (s.0 - 2.0 * ix).max(1.0),
            (s.1 - header_height().as_f32() - m::LAYOUT_MEDIA_VIEWER_FOOTER.as_f32() - 2.0 * iy)
                .max(1.0),
        )
    }

    fn zoom(&mut self, f: impl FnOnce(&mut ViewState, (f32, f32), (f32, f32)), window: &Window) {
        if let Some(n) = self.natural() {
            f(&mut self.view, n, Self::stage(window));
        }
    }

    pub fn zoom_in(&mut self, window: &Window, cx: &mut Context<Self>) {
        self.pdf_zoom_in(cx);
        self.zoom(|v, n, s| v.zoom_in(n, s), window);
        cx.notify();
    }

    pub fn zoom_out(&mut self, window: &Window, cx: &mut Context<Self>) {
        self.pdf_zoom_out(cx);
        self.zoom(|v, n, s| v.zoom_out(n, s), window);
        cx.notify();
    }

    pub fn actual_size(&mut self, window: &Window, cx: &mut Context<Self>) {
        self.pdf_zoom(|_| Some(1.0), cx);
        self.zoom(|v, n, s| v.actual_size(n, s), window);
        cx.notify();
    }

    pub fn fit(&mut self, cx: &mut Context<Self>) {
        self.pdf_zoom(|_| None, cx);
        self.view.fit();
        cx.notify();
    }

    /// Pans like a drag by `d` (visual tests).
    #[doc(hidden)]
    pub fn pan_for_tests(&mut self, d: (f32, f32), window: &Window, cx: &mut Context<Self>) {
        self.pan_by(d, window, cx);
    }

    fn pan_by(&mut self, d: (f32, f32), window: &Window, cx: &mut Context<Self>) {
        if let Some(n) = self.natural() {
            self.view.pan_by(d, n, Self::stage(window));
            cx.notify();
        }
    }

    fn download(&mut self, cx: &mut Context<Self>) {
        if let Some(it) = self.gallery.current() {
            let f = it.file.clone();
            self.host.download(&f, cx);
        }
    }

    fn open_external(&mut self, cx: &mut Context<Self>) {
        if let Some(it) = self.gallery.current() {
            let f = it.file.clone();
            self.host.open_external(&f, cx);
        }
    }

    fn open_in_channel(&mut self, cx: &mut Context<Self>) {
        if let Some(it) = self.gallery.current() {
            let id = it.message.clone();
            self.host.open_in_channel(&id, cx);
        }
    }

    /// Copies the image on screen (its original bytes from the disk cache).
    pub fn copy(&mut self, cx: &mut Context<Self>) {
        self.pdf_copy(cx);
        let Some(src) = self.gallery.current().and_then(|it| source(&it.file)) else {
            return;
        };
        if !matches!(self.images.state(&src), Some(ViewerState::Ready(_))) {
            return;
        }
        let Some(path) = self.images.cached_path(&src) else {
            return;
        };
        // The file copied, not whatever is on screen when the read ends.
        let key = self.copy_key.clone();
        cx.spawn(async move |this, cx| {
            let bytes = cx
                .background_executor()
                .spawn(async move { std::fs::read(path).ok() })
                .await;
            let Some(image) = bytes.and_then(clipboard_image) else {
                return;
            };
            let _ = this.update(cx, |_, cx| {
                components::copy_feedback::copy(key, gpui::ClipboardItem::new_image(&image), cx);
            });
        })
        .detach();
    }

    fn on_key(&mut self, ev: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let k = &ev.keystroke;
        let cmd = k.modifiers.platform || k.modifiers.control;
        if self.clip.is_some()
            && !cmd
            && !k.modifiers.alt
            && let Some(key) = ClipKey::from_key(&k.key)
        {
            if self.clip_control(ClipControl::Key(key), window, cx) {
                cx.stop_propagation();
            }
            return;
        }
        match k.key.as_str() {
            "escape" if window.is_fullscreen() => self.toggle_full_screen(window, cx),
            "escape" => window.remove_window(),
            "c" if cmd => self.copy(cx),
            "a" if cmd && self.pdf_ready() => self.pdf_select_all(cx),
            "w" if cmd => window.remove_window(),
            _ if cmd || k.modifiers.alt => return,
            key if self.pdf_key(key, k.modifiers.shift, cx) => {}
            "left" => self.prev(cx),
            "right" => self.next(cx),
            "=" | "+" => self.zoom_in(window, cx),
            "-" => self.zoom_out(window, cx),
            "0" => self.actual_size(window, cx),
            "f" => self.fit(cx),
            _ => return,
        }
        cx.stop_propagation();
    }

    /// The header's time of the current file (a test hook).
    pub fn shown_time(&self, cx: &App) -> Option<String> {
        let l = i18n::gpui::localizer(cx);
        self.gallery.current().map(|it| self.when(it, &l, cx))
    }

    /// "Today 10:44", "Yesterday 10:44", else the date and time.
    fn when(&self, it: &ViewerItem, l: &i18n::Localizer, cx: &App) -> String {
        use components::timeline_dividers::local_day;
        let (clock, tz) = (self.gallery.clock, &self.gallery.tz);
        let ts = &it.shown_ts();
        let time = components::message_row::format_time(ts, clock, tz, l);
        let day = components::message_row::secs(ts).and_then(|s| local_day(s, tz));
        let today = local_day(components::now_secs(cx), tz);
        match (day, today) {
            (Some(d), Some(t)) if d == t => t!(l, "media-viewer-today", time = time).into_owned(),
            (Some(d), Some(t)) if d.tomorrow().ok() == Some(t) => {
                t!(l, "media-viewer-yesterday", time = time).into_owned()
            }
            _ => components::message_row::format_date_time(ts, clock, tz, l),
        }
    }
}

/// An icon button that runs `f` on the viewer. A press never starts a window
/// drag from the header.
fn action(
    id: &'static str,
    icon: IconName,
    label: String,
    colors: &ThemeColors,
    this: &gpui::Entity<MediaViewer>,
    f: impl Fn(&mut MediaViewer, &mut Window, &mut Context<MediaViewer>) + 'static,
) -> gpui::Stateful<gpui::Div> {
    let this = this.clone();
    icon_button(id, icon, label, colors, move |window, cx| {
        this.update(cx, |v, cx| f(v, window, cx))
    })
    .debug_selector(move || id.into())
    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
}

impl Render for MediaViewer {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme_colors = *cx.theme().colors();
        let tokens = themes::parla_tokens(cx.theme());
        let colors = themes::viewer_colors(&theme_colors, &tokens);
        let l = i18n::gpui::localizer(cx);
        let this = cx.entity();
        let stage = Self::stage(window);
        let full = window.is_fullscreen();
        // A clip plays in a 16:9 player as large as the stage (the whole
        // window in full screen, where the header and footer step aside).
        let clip_el: Option<AnyElement> = match self.clip.as_mut() {
            Some(ctl) => {
                ctl.set_full_screen(full);
                ctl.tick();
                // Frames move only while playing (or just after a seek).
                if ctl.wants_frame() {
                    window.request_animation_frame();
                }
                let area = if full {
                    pair(window.viewport_size())
                } else {
                    stage
                };
                let w = area.0.min(area.1 * 16.0 / 9.0);
                let on = ctl.on().cloned();
                components::clip::render_open_clip_sized(
                    ctl,
                    &self.clip_focus,
                    cx.theme(),
                    &l,
                    "media-viewer-clip",
                    size(px(w), px(w * 9.0 / 16.0)),
                )
                .map(|p| {
                    p.debug_selector(|| "media-viewer-clip".into())
                        .when_some(on, |p, on| {
                            p.on_click(move |_, window, cx| {
                                on(ClipControl::PlayPause, window, cx);
                            })
                        })
                        .into_any_element()
                })
            }
            None => None,
        };
        let bare = full && clip_el.is_some();
        let item = self.gallery.current().cloned();
        let src = item.as_ref().and_then(|it| source(&it.file));
        let state = src.as_ref().and_then(|s| self.images.state(s));
        // A GIF plays here as it does in a message (`gifs.autoplay_in_messages`).
        let autoplay = ::media::autoplay_setting(cx);
        let anim = src
            .as_ref()
            .filter(|_| {
                autoplay != settings::GifAutoplay::Never
                    && components::motion(cx) != components::Motion::Frozen
            })
            .and_then(|s| self.images.animation(s));
        let natural = self.natural();
        if let Some(n) = natural {
            // The window may have been resized since the last pan.
            self.view.clamp(n, stage);
        }

        // Header: avatar, file name and meta line, zoom group, actions.
        let mut meta = String::new();
        if let Some(it) = &item {
            let time = self.when(it, &l, cx);
            let size = components::files::format_size(it.file.size, &l);
            meta = match &self.gallery.place {
                Some(p) => t!(
                    l,
                    "media-viewer-meta",
                    sender = it.sender.to_string(),
                    place = p.to_string(),
                    time = time,
                    size = size
                ),
                None => t!(
                    l,
                    "media-viewer-meta-direct",
                    sender = it.sender.to_string(),
                    time = time,
                    size = size
                ),
            }
            .into_owned();
            if let Some((w, h)) = natural {
                meta.push_str(" · ");
                meta.push_str(&t!(l, "media-viewer-dimensions", width = w, height = h));
            }
        }
        let name: SharedString = item
            .as_ref()
            .map(|it| {
                it.file
                    .title
                    .as_deref()
                    .filter(|t| !t.is_empty())
                    .unwrap_or(&it.file.name)
                    .to_string()
                    .into()
            })
            .unwrap_or_default();
        let sender = item
            .as_ref()
            .map(|it| it.sender.to_string())
            .unwrap_or_default();
        let is_image = src.is_some();
        let ready = matches!(state, Some(ViewerState::Ready(_)));
        let left = if cfg!(target_os = "macos") {
            m::LAYOUT_TITLEBAR_LIGHTS
        } else {
            m::SPACE_7
        };

        // The pages take the whole width between header and footer.
        let pdf_el = self.pdf_element(
            (
                window.viewport_size().width.as_f32(),
                (window.viewport_size().height - header_height() - m::LAYOUT_MEDIA_VIEWER_FOOTER)
                    .as_f32()
                    .max(1.0),
            ),
            window,
            cx,
        );
        let pdf_ready = self.pdf_ready();
        let pdf_position = self.pdf_position();
        let percent = self
            .pdf_percent()
            .unwrap_or_else(|| natural.map_or(100, |n| self.view.percent(n, stage)));
        let fit_label = if pdf_ready {
            t!(l, "media-viewer-fit-width")
        } else {
            t!(l, "media-viewer-fit")
        }
        .into_owned();
        let actual_label = t!(l, "media-viewer-actual-size").into_owned();
        let actual = {
            let this = this.clone();
            let (hover, muted) = (colors.element_hover, colors.text_muted);
            let r = ring(&tokens);
            on_activate_app(
                div()
                    .id("media-viewer-actual-size")
                    .debug_selector(|| "media-viewer-actual-size".into())
                    .flex()
                    .flex_none()
                    .items_center()
                    .justify_center()
                    .size(m::text_rows(
                        m::LAYOUT_TITLEBAR_BUTTON,
                        &[m::font_size_xs()],
                    ))
                    .rounded(m::radius_md())
                    .cursor_pointer()
                    .tab_stop(true)
                    .focusable()
                    .text_size(m::font_size_xs())
                    .font_weight(m::font_weight_semibold())
                    .text_color(muted)
                    .hover(move |s| s.bg(hover))
                    .focus_visible(move |s| s.shadow(r.clone()))
                    .tooltip(components::reactions::tooltip_shared(actual_label.into()))
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .child("1:1"),
                move |window, cx| this.update(cx, |v, cx| v.actual_size(window, cx)),
            )
        };
        let zoom_group = div()
            .flex()
            .items_center()
            .gap(m::SPACE_1)
            .p(m::SPACE_1)
            .rounded(m::radius_md())
            .bg(tokens.viewer_control_hover)
            .child(action(
                "media-viewer-zoom-out",
                ZOOM_OUT_ICON,
                t!(l, "media-viewer-zoom-out").into_owned(),
                &colors,
                &this,
                |v, w, cx| v.zoom_out(w, cx),
            ))
            .child(
                div()
                    .debug_selector(|| "media-viewer-percent".into())
                    .w(m::LAYOUT_MEDIA_VIEWER_ZOOM_LABEL)
                    .text_center()
                    .text_size(m::font_size_xs())
                    .font_weight(m::font_weight_semibold())
                    .child(t!(l, "media-viewer-percent", value = percent).into_owned()),
            )
            .child(action(
                "media-viewer-zoom-in",
                ZOOM_IN_ICON,
                t!(l, "media-viewer-zoom-in").into_owned(),
                &colors,
                &this,
                |v, w, cx| v.zoom_in(w, cx),
            ))
            .child(actual)
            .child(action(
                "media-viewer-fit",
                IconName::Grid,
                fit_label,
                &colors,
                &this,
                |v, _, cx| v.fit(cx),
            ));

        // A labelled button: on the dark header (`dark`) or the themed card.
        let text_button =
            |id: &'static str,
             icon: IconName,
             label: String,
             dark: bool,
             f: fn(&mut MediaViewer, &mut Context<MediaViewer>)| {
                let this = this.clone();
                let c = if dark { colors } else { theme_colors };
                let hover = c.element_hover;
                let r = if dark {
                    ring(&tokens)
                } else {
                    components::controls::ring(&theme_colors)
                };
                on_activate_app(
                    button_frame(id, ButtonKind::Secondary, true, &c)
                        .min_h(m::LAYOUT_TITLEBAR_BUTTON)
                        .px(m::SPACE_5)
                        .py(m::SPACE_0)
                        .gap(m::SPACE_2)
                        .rounded(m::radius_sm())
                        .text_size(m::font_size_xs())
                        .when(dark, |d| {
                            d.bg(tokens.viewer_control_hover)
                                .border_color(tokens.viewer_border)
                                .text_color(tokens.viewer_text)
                        })
                        .hover(move |s| s.bg(hover))
                        .focus_visible(move |s| s.shadow(r.clone()))
                        .debug_selector(move || id.into())
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .child(Icon::new(icon).size(m::ICON_SIZE_SM).color(c.text_muted))
                        .child(label),
                    move |_, cx| this.update(cx, f),
                )
            };

        let header = crate::titlebar::draggable(
            div()
                .flex()
                .flex_none()
                .items_center()
                .gap(m::SPACE_5)
                .h(header_height())
                .debug_selector(|| "media-viewer-header".into())
                .pl(left)
                .pr(m::SPACE_5)
                .bg(tokens.viewer_bg)
                .text_color(tokens.viewer_text)
                .border_b(m::border_width_hairline())
                .border_color(tokens.viewer_border),
        )
        .child(components::message_row::avatar(&sender, cx.theme(), None))
        .child(
            div()
                .flex()
                .flex_col()
                .flex_1()
                .min_w_0()
                .overflow_hidden()
                .child(
                    div()
                        .debug_selector(|| "media-viewer-name".into())
                        .truncate()
                        .text_size(m::font_size_sm())
                        .font_weight(m::font_weight_semibold())
                        .child(name.clone()),
                )
                .child(
                    div()
                        .truncate()
                        .text_size(m::font_size_xs())
                        .text_color(tokens.viewer_muted)
                        .child(meta),
                ),
        )
        .when(is_image || pdf_ready, |d| d.child(zoom_group))
        .when(is_image && ready || self.pdf_has_selection(), |d| {
            let this = this.clone();
            d.child(
                components::copy_feedback::copy_icon_button_with(
                    "media-viewer-copy",
                    self.copy_key.clone(),
                    if pdf_ready {
                        t!(l, "media-viewer-copy-text")
                    } else {
                        t!(l, "media-viewer-copy")
                    }
                    .into_owned(),
                    components::controls::IconButtonSize::Large,
                    &colors,
                    cx.theme().status().success,
                    cx,
                    move |_, cx| this.update(cx, |v, cx| v.copy(cx)),
                )
                .debug_selector(|| "media-viewer-copy".into())
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation()),
            )
        })
        .child(action(
            "media-viewer-download",
            IconName::Download,
            t!(l, "media-viewer-download").into_owned(),
            &colors,
            &this,
            |v, _, cx| v.download(cx),
        ))
        .child(action(
            "media-viewer-open-external",
            IconName::External,
            t!(l, "media-viewer-open-external").into_owned(),
            &colors,
            &this,
            |v, _, cx| v.open_external(cx),
        ))
        // A file listed without a message (the Files page) has nowhere to jump to.
        .children(item.as_ref().is_some_and(ViewerItem::has_message).then(|| {
            text_button(
                "media-viewer-open-in-channel",
                IconName::External,
                t!(l, "media-viewer-open-in-channel").into_owned(),
                true,
                |v, cx| v.open_in_channel(cx),
            )
        }))
        .child(action(
            "media-viewer-close",
            IconName::X,
            t!(l, "media-viewer-close").into_owned(),
            &colors,
            &this,
            |_, w, _| w.remove_window(),
        ));

        // Stage: the image (or a loading, failed or PDF card), with previous and next.
        let card = |title: SharedString, line: String, note: String| -> AnyElement {
            div()
                .debug_selector(|| "media-viewer-card".into())
                .flex()
                .flex_col()
                .gap(m::SPACE_3)
                .w(m::LAYOUT_MEDIA_VIEWER_CARD)
                .p(m::SPACE_6)
                .rounded(m::radius_lg())
                .border(m::border_width_hairline())
                .border_color(theme_colors.border)
                .bg(theme_colors.elevated_surface_background)
                .text_color(theme_colors.text)
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(m::SPACE_3)
                        .child(
                            Icon::new(IconName::File)
                                .size(m::ICON_SIZE_LG)
                                .color(theme_colors.text_muted),
                        )
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .min_w_0()
                                .child(
                                    div()
                                        .truncate()
                                        .text_size(m::font_size_sm())
                                        .font_weight(m::font_weight_semibold())
                                        .child(title),
                                )
                                .child(
                                    div()
                                        .text_size(m::font_size_xs())
                                        .text_color(tokens.text_subtle)
                                        .child(line),
                                ),
                        ),
                )
                .child(
                    div()
                        .text_size(m::font_size_xs())
                        .text_color(theme_colors.text_muted)
                        .child(note),
                )
                .child(div().flex().child(text_button(
                    "media-viewer-card-open",
                    IconName::External,
                    t!(l, "media-viewer-open-external").into_owned(),
                    false,
                    |v, cx| v.open_external(cx),
                )))
                .into_any_element()
        };
        let size_text = item
            .as_ref()
            .map(|it| components::files::format_size(it.file.size, &l))
            .unwrap_or_default();
        let body: AnyElement = if let Some(c) = clip_el {
            c
        } else if let Some(pdf) = pdf_el {
            pdf
        } else {
            match (&item, &state) {
                (Some(it), _) if it.file.kind == FileKind::Pdf => match self.pdf_failure() {
                    None if it.file.download.is_some() => div()
                        .debug_selector(|| "media-viewer-loading".into())
                        .text_size(m::font_size_sm())
                        .text_color(tokens.viewer_muted)
                        .child(t!(l, "media-viewer-pdf-loading").into_owned())
                        .into_any_element(),
                    failure => card(
                        name.clone(),
                        t!(l, "media-viewer-pdf", size = size_text.clone()).into_owned(),
                        match failure {
                            Some(PdfFailure::Encrypted) => t!(l, "media-viewer-pdf-encrypted"),
                            Some(PdfFailure::TooLarge) => t!(l, "media-viewer-pdf-too-large"),
                            _ => t!(l, "media-viewer-pdf-broken"),
                        }
                        .into_owned(),
                    ),
                },
                (Some(_), _) if src.is_none() => card(
                    name.clone(),
                    size_text.clone(),
                    t!(l, "media-viewer-failed").into_owned(),
                ),
                (_, Some(ViewerState::Ready(i))) => {
                    let n = (i.natural.0 as f32, i.natural.1 as f32);
                    let ((w, h), (x, y)) = self.view.layout(n, stage);
                    let (ix, iy) = Self::stage_inset();
                    // The frame carries the shadow; the picture (still, or an
                    // animation painted frame by frame) fills it.
                    let picture = match anim {
                        Some(anim) => ::media::animation_canvas(anim, autoplay, n, false)
                            .size_full()
                            .into_any_element(),
                        None => img(i.image.clone())
                            .size_full()
                            .rounded(m::radius_sm())
                            .into_any_element(),
                    };
                    div()
                        .debug_selector(|| "media-viewer-image".into())
                        .absolute()
                        // design: allow intrinsic image size and pan offset inside the margins
                        .left(px(x + ix))
                        .top(px(y + iy))
                        .w(px(w))
                        .h(px(h))
                        .rounded(m::radius_sm())
                        .shadow(components::controls::shadow(
                            components::controls::Shadow::Xl2,
                        ))
                        .child(picture)
                        .into_any_element()
                }
                (_, Some(ViewerState::Failed)) => card(
                    name.clone(),
                    size_text.clone(),
                    t!(l, "media-viewer-failed").into_owned(),
                ),
                _ => div()
                    .debug_selector(|| "media-viewer-loading".into())
                    .text_size(m::font_size_sm())
                    .text_color(tokens.viewer_muted)
                    .child(t!(l, "media-viewer-loading").into_owned())
                    .into_any_element(),
            }
        };
        let can_pan = natural.is_some_and(|n| self.view.can_pan(n, stage));
        let nav = |id: &'static str, icon, label: String, prev: bool| {
            action(id, icon, label, &colors, &this, move |v, _, cx| {
                if prev { v.prev(cx) } else { v.next(cx) }
            })
            .absolute()
            .top(px(
                (stage.1 - m::LAYOUT_MEDIA_VIEWER_NAV.as_f32()) / 2.0 + Self::stage_inset().1
            )) // design: allow centred on the stage
            .size(m::LAYOUT_MEDIA_VIEWER_NAV)
            .rounded(m::radius_full())
            .border(m::border_width_hairline())
            .border_color(tokens.viewer_border)
            .bg(tokens.viewer_nav_bg)
        };
        let stage_el = div()
            .id("media-viewer-stage")
            .debug_selector(|| "media-viewer-stage".into())
            .relative()
            .flex()
            .flex_1()
            .min_h_0()
            .items_center()
            .justify_center()
            .overflow_hidden()
            .bg(tokens.viewer_stage)
            .when(can_pan, |d| d.cursor_grab())
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|v, ev: &MouseDownEvent, _, _| v.drag = Some(ev.position)),
            )
            .on_mouse_up(MouseButton::Left, cx.listener(|v, _, _, _| v.drag = None))
            .on_mouse_move(cx.listener(|v, ev: &MouseMoveEvent, window, cx| {
                let Some(last) = v.drag else { return };
                if ev.pressed_button != Some(MouseButton::Left) {
                    v.drag = None;
                    return;
                }
                v.drag = Some(ev.position);
                let d = ev.position - last;
                v.pan_by((d.x.as_f32(), d.y.as_f32()), window, cx);
            }))
            .on_scroll(cx.listener(|v, ev: &ScrollEvent, window, cx| {
                let d = ev.delta.pixel_delta(m::font_size_md());
                v.pan_by((d.x.as_f32(), d.y.as_f32()), window, cx);
            }))
            .child(body)
            .children(pdf_position.map(|(page, count)| {
                div()
                    .debug_selector(|| "media-viewer-pdf-position".into())
                    .absolute()
                    .bottom(m::SPACE_5)
                    .px(m::SPACE_5)
                    .py(m::SPACE_2)
                    .rounded(m::radius_full())
                    .border(m::border_width_hairline())
                    .border_color(tokens.viewer_border)
                    .bg(tokens.viewer_nav_bg)
                    .text_size(m::font_size_xs())
                    .child(
                        t!(l, "media-viewer-pdf-position", page = page, count = count).into_owned(),
                    )
            }))
            .when(self.gallery.has_prev(), |d| {
                d.child(
                    nav(
                        "media-viewer-prev",
                        IconName::ChevLeft,
                        t!(l, "media-viewer-prev").into_owned(),
                        true,
                    )
                    .left(m::SPACE_8),
                )
            })
            .when(self.gallery.has_next(), |d| {
                d.child(
                    nav(
                        "media-viewer-next",
                        IconName::ChevRight,
                        t!(l, "media-viewer-next").into_owned(),
                        false,
                    )
                    .right(m::SPACE_8),
                )
            });

        // Footer: position, the thumbnail strip, the key hint.
        let (index, count) = (self.gallery.index() + 1, self.gallery.len());
        let position = match &self.gallery.place {
            Some(p) => t!(
                l,
                "media-viewer-position-in",
                index = index,
                count = count,
                place = p.to_string()
            ),
            None => t!(l, "media-viewer-position", index = index, count = count),
        }
        .into_owned();
        let mut strip = div().flex().flex_1().justify_center().gap(m::SPACE_4);
        for i in self.strip_range() {
            let it = &self.gallery.items()[i];
            let on = i == self.gallery.index();
            let thumb = Self::thumb_src(&it.file).and_then(|s| match self.images.thumb(&s) {
                Some(ViewerState::Ready(t)) => Some(t.image),
                _ => None,
            });
            let this = this.clone();
            let r = ring(&tokens);
            strip = strip.child(on_activate_app(
                div()
                    .id(("media-viewer-thumb", i))
                    .debug_selector(move || format!("media-viewer-thumb-{i}"))
                    .flex_none()
                    .w(m::LAYOUT_MEDIA_VIEWER_THUMB_WIDTH)
                    .h(m::LAYOUT_MEDIA_VIEWER_THUMB_HEIGHT)
                    .overflow_hidden()
                    .rounded(m::radius_sm())
                    .border(m::border_width_strong())
                    .border_color(if on {
                        tokens.signal
                    } else {
                        gpui::transparent_black()
                    })
                    .bg(tokens.viewer_stage)
                    // Board `.thumb { opacity: .6 }`.
                    .when(!on, |d| {
                        d.opacity(theme_colors.opacity.receded.unwrap_or(0.6))
                    })
                    .cursor_pointer()
                    .tab_stop(true)
                    .focusable()
                    .focus_visible(move |s| s.shadow(r.clone()))
                    .tooltip(components::reactions::tooltip_shared(
                        it.file.name.to_string().into(),
                    ))
                    // overflow_hidden clips to a rectangle: round the picture too.
                    .children(thumb.map(|t| img(t).size_full().rounded(m::radius_sm()))),
                move |_, cx| this.update(cx, |v, cx| v.select(i, cx)),
            ));
        }
        let kbd = |k: &'static str| {
            div()
                .px(m::SPACE_2)
                .rounded(m::radius_sm())
                .border(m::border_width_hairline())
                .border_color(tokens.viewer_border)
                .text_color(tokens.viewer_muted)
                .child(components::keycap::glyph_row(
                    &k.into(),
                    m::ICON_SIZE_SM,
                    tokens.viewer_muted,
                    cx,
                ))
        };
        let footer = div()
            .flex()
            .flex_none()
            .items_center()
            .gap(m::SPACE_4)
            .h(m::LAYOUT_MEDIA_VIEWER_FOOTER)
            .px(m::SPACE_7)
            .bg(tokens.viewer_bg)
            .border_t(m::border_width_hairline())
            .border_color(tokens.viewer_border)
            .text_size(m::font_size_xs())
            .child(
                div()
                    .debug_selector(|| "media-viewer-position".into())
                    .w(m::LAYOUT_MEDIA_VIEWER_META)
                    .truncate()
                    .text_color(tokens.viewer_muted)
                    .child(position),
            )
            .child(strip)
            .child(
                div()
                    .w(m::LAYOUT_MEDIA_VIEWER_META)
                    .flex()
                    .justify_end()
                    .gap(m::SPACE_2)
                    .when(count > 1, |d| {
                        d.child(kbd(components::keycap::LEFT))
                            .child(kbd(components::keycap::RIGHT))
                    }),
            );

        div()
            .id("media-viewer")
            .track_focus(&self.focus)
            .key_context("MediaViewer")
            .on_key_down(cx.listener(Self::on_key))
            .flex()
            .flex_col()
            .size_full()
            .bg(tokens.viewer_bg)
            .text_color(tokens.viewer_text)
            .font_family(components::live_settings::ui_font(cx).0)
            .when(!bare, |d| d.child(header))
            .child(stage_el)
            .when(!bare, |d| d.child(footer))
    }
}

/// The open viewer window, reused for the next image clicked, and the
/// workspace its files belong to.
#[derive(Default)]
struct OpenViewer(
    Option<WindowHandle<MediaViewer>>,
    Option<settings::WorkspaceKey>,
);

impl Global for OpenViewer {}

/// A viewer window was asked for and is still opening: another request
/// meanwhile opens no second window.
#[derive(Default)]
struct OpeningViewer(
    components::open_window::Opening,
    Option<settings::WorkspaceKey>,
);

impl Global for OpeningViewer {}

/// The viewer window, when one is open.
pub fn open_window(cx: &App) -> Option<WindowHandle<MediaViewer>> {
    cx.try_global::<OpenViewer>().and_then(|o| o.0)
}

/// Closes the viewer (workspace switch, sign-out, workspace removal).
pub fn close(cx: &mut App) {
    // A window still opening is not wanted either: it is removed when it appears.
    cx.default_global::<OpeningViewer>().0.cancel();
    if let Some(h) = cx.try_global::<OpenViewer>().and_then(|o| o.0) {
        let _ = h.update(cx, |_, window, _| window.remove_window());
        cx.set_global(OpenViewer(None, None));
    }
}

/// Closes the viewer when it shows files of `ws` (or of an unknown
/// workspace): the main window that showed `ws` switched to another one.
pub fn close_for(ws: &settings::WorkspaceKey, cx: &mut App) {
    let opening = cx.default_global::<OpeningViewer>();
    if opening.0.busy() && opening.1.as_ref().is_none_or(|k| k == ws) {
        opening.0.cancel();
    }
    let shown = cx.try_global::<OpenViewer>().and_then(|o| o.1.clone());
    if shown.is_none_or(|k| &k == ws) {
        close(cx);
    }
}

/// Opens the viewer on `gallery`, or shows it in the viewer already open.
/// Images load through the [`::media::ImageCache`] of the host's
/// workspace (its fetcher and disk cache); without one nothing opens.
pub fn open(gallery: Gallery, host: Rc<dyn ViewerHost>, cx: &mut App) {
    show(gallery, host, cx, |_, _| {});
}

/// [`open`], calling `then` with the viewer window that shows `gallery`: at
/// once for a viewer already open, else when the new window exists. `false`
/// when nothing will open (an empty gallery, no image cache for the host's
/// workspace, or a viewer window still opening); `then` is not called then.
fn show(
    gallery: Gallery,
    host: Rc<dyn ViewerHost>,
    cx: &mut App,
    then: impl FnOnce(WindowHandle<MediaViewer>, &mut App) + 'static,
) -> bool {
    if gallery.is_empty() || cx.default_global::<OpeningViewer>().0.busy() {
        return false;
    }
    let ws = host.workspace(cx);
    let images = |cx: &App| {
        match &ws {
            Some(ws) => ::media::image_cache_of(ws, cx),
            None => ::media::image_cache(None, cx),
        }
        .map(|c| ViewerCache::with_budget(c.fetcher(), c.disk_dir().to_path_buf(), c.disk_budget()))
    };
    let Some(first) = images(cx) else {
        return false;
    };
    if let Some(h) = open_window(cx) {
        let (g, host2) = (gallery.clone(), host.clone());
        let mut fresh = Some(first);
        let reused = h
            .update(cx, |v, window, cx| {
                if let Some(images) = fresh.take() {
                    v.set_gallery(g, images, host2, window, cx);
                }
                window.activate_window();
                v.focus(window, cx);
            })
            .is_ok();
        if reused {
            if let Some(o) = cx.try_global::<OpenViewer>().map(|o| o.0) {
                cx.set_global(OpenViewer(o, ws.clone()));
            }
            then(h, cx);
            return true;
        }
        let Some(again) = images(cx) else {
            return false;
        };
        open_new(gallery, again, host, cx, then);
        return true;
    }
    open_new(gallery, first, host, cx, then);
    true
}

/// Opens the viewer on the video clip of `gallery` (Open in viewer or Full
/// screen on its card), playing on from `clip` through a decoder from
/// `factory`, full screen when asked. `Err` gives the clip back when no
/// viewer window could take it.
pub fn open_clip(
    gallery: Gallery,
    clip: ClipHandoff,
    full_screen: bool,
    host: Rc<dyn ViewerHost>,
    factory: PlayerFactory,
    cx: &mut App,
) -> Result<(), Box<ClipHandoff>> {
    // The window may still be opening: the clip goes in once it exists. Then
    // a window that fails to open takes the clip with it (nothing to give back).
    let slot = Rc::new(std::cell::RefCell::new(Some((clip, factory))));
    let taken = slot.clone();
    let accepted = show(gallery, host, cx, move |h, cx| {
        let Some((c, f)) = taken.borrow_mut().take() else {
            return;
        };
        let (mut clip, mut factory) = (Some(c), Some(f));
        let _ = h.update(cx, |v, window, cx| {
            if let (Some(c), Some(f)) = (clip.take(), factory.take()) {
                v.set_clip(c, f, cx);
            }
            if full_screen && !window.is_fullscreen() {
                window.toggle_fullscreen();
            }
        });
    });
    if accepted {
        return Ok(());
    }
    match slot.borrow_mut().take() {
        Some((clip, _)) => Err(Box::new(clip)),
        None => Ok(()),
    }
}

fn open_new(
    gallery: Gallery,
    images: ViewerCache,
    host: Rc<dyn ViewerHost>,
    cx: &mut App,
    then: impl FnOnce(WindowHandle<MediaViewer>, &mut App) + 'static,
) {
    let ws = host.workspace(cx);
    let bounds = Bounds::centered(
        None,
        size(m::LAYOUT_WINDOW_MEDIA_WIDTH, m::LAYOUT_WINDOW_MEDIA_HEIGHT),
        cx,
    );
    let opening = cx.default_global::<OpeningViewer>();
    let id = opening.0.begin();
    opening.1 = ws.clone();
    components::open_window::open_then(
        cx,
        crate::window_options::media_viewer(bounds),
        move |window, cx| {
            let v = cx.new(|cx| MediaViewer::new(gallery, images, host, cx));
            v.update(cx, |v, cx| {
                v.watch(window, cx);
                v.focus(window, cx);
            });
            v
        },
        move |opened, cx| {
            let wanted = cx.default_global::<OpeningViewer>().0.finish(id);
            if let (false, Some(h)) = (wanted, opened) {
                // Closed while it opened.
                let _ = h.update(cx, |_, window, _| window.remove_window());
                return;
            }
            if let Some(h) = opened {
                cx.set_global(OpenViewer(Some(h), ws));
                then(h, cx);
            }
        },
    );
}
