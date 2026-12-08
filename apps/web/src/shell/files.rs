//! The image viewer over the window: the images of the open conversation one
//! at a time, with previous and next, a download and a close button. Escape
//! belongs to the shell (it closes the overlay and gives the keyboard back to
//! where it was); the arrow keys step and Tab stays inside the viewer.

use components::FileNotice;
use components::controls::{ButtonKind, button, icon_button, on_activate_app};
use components::icon::{Icon, IconName};
use components::media::{DecodeBounds, ViewerCache, ViewerState};
use components::media_viewer::Gallery;
use gpui::{
    Context, Entity, EventEmitter, FocusHandle, Focusable, IntoElement, ObjectFit, Render,
    Subscription, Window, div, img, prelude::*,
};
use themes::{ActiveTheme, metrics, parla_tokens, viewer_colors};

use super::{Shell, WebSession};

/// What the browser app decodes for the viewer: less than the desktop, which
/// has more memory to spare (a 16 megapixel photo is about 64 MB decoded).
pub const WEB_DECODE_BOUNDS: DecodeBounds = DecodeBounds {
    pixels: 16 * 1000 * 1000,
    bytes: 64 * 1024 * 1024,
};

/// What the viewer asks of the shell.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FileViewerEvent {
    Close,
}

/// The viewer of one gallery.
pub struct FileViewer {
    session: Entity<WebSession>,
    gallery: Gallery,
    cache: ViewerCache,
    /// The viewer's own handle: the keys land here when no control has focus.
    focus: FocusHandle,
    download_focus: FocusHandle,
    close_focus: FocusHandle,
    prev_focus: FocusHandle,
    next_focus: FocusHandle,
    /// The action inside a failed or preview-less state.
    status_focus: FocusHandle,
    /// The notice last drawn, so only a change repaints the viewer.
    notice: Option<FileNotice>,
    _session_sub: Subscription,
}

impl EventEmitter<FileViewerEvent> for FileViewer {}

impl Focusable for FileViewer {
    fn focus_handle(&self, _: &gpui::App) -> FocusHandle {
        self.focus.clone()
    }
}

impl FileViewer {
    pub(super) fn new(
        session: Entity<WebSession>,
        gallery: Gallery,
        cx: &mut Context<Self>,
    ) -> Self {
        // No folder: the browser app keeps images in memory only, and decodes
        // less than the desktop does.
        let cache = ViewerCache::new(session.read(cx).media_fetcher(), std::path::PathBuf::new())
            .with_bounds(WEB_DECODE_BOUNDS);
        let sub = cx.observe(&session, |this, session, cx| {
            let now = session.read(cx).viewer_notice();
            if now != this.notice {
                this.notice = now;
                cx.notify();
            }
        });
        let mut this = Self {
            notice: session.read(cx).viewer_notice(),
            session,
            gallery,
            cache,
            focus: cx.focus_handle().tab_stop(true),
            download_focus: cx.focus_handle().tab_stop(true),
            close_focus: cx.focus_handle().tab_stop(true),
            prev_focus: cx.focus_handle().tab_stop(true),
            next_focus: cx.focus_handle().tab_stop(true),
            status_focus: cx.focus_handle().tab_stop(true),
            _session_sub: sub,
        };
        this.want(cx);
        this
    }

    /// Keeps the image shown and its neighbour decoded, drops the rest.
    fn want(&mut self, cx: &mut Context<Self>) {
        let wanted = self.gallery.wanted();
        self.cache
            .want(&wanted, |v: &mut FileViewer| &mut v.cache, cx);
    }

    /// The position of the file shown.
    pub fn index(&self) -> usize {
        self.gallery.index()
    }

    /// How many files the viewer steps through.
    pub fn len(&self) -> usize {
        self.gallery.len()
    }

    pub fn is_empty(&self) -> bool {
        self.gallery.is_empty()
    }

    /// The name of the file shown.
    pub fn current_name(&self) -> Option<String> {
        self.gallery.current().map(|i| i.file.name.to_string())
    }

    /// What the stage says instead of a picture: the id of the text, or none
    /// while the image is drawn.
    pub fn status_id(&self) -> Option<&'static str> {
        let item = self.gallery.current()?;
        let Some(source) = components::media_viewer::source(&item.file) else {
            return Some("viewer-no-preview");
        };
        match self.cache.state(&source) {
            Some(ViewerState::Ready(_)) => None,
            Some(ViewerState::Failed) => Some("viewer-failed"),
            _ => Some("viewer-loading"),
        }
    }

    /// The controls Tab visits, in order, with the ones that exist now.
    fn controls(&self) -> Vec<(&'static str, FocusHandle)> {
        let mut v = vec![
            ("download", self.download_focus.clone()),
            ("close", self.close_focus.clone()),
        ];
        if self.gallery.has_prev() {
            v.push(("prev", self.prev_focus.clone()));
        }
        if self.gallery.has_next() {
            v.push(("next", self.next_focus.clone()));
        }
        if matches!(
            self.status_id(),
            Some("viewer-failed" | "viewer-no-preview")
        ) {
            v.push(("status-download", self.status_focus.clone()));
        }
        v
    }

    /// The control that has the keyboard, if one does.
    pub fn focused_control(&self, window: &Window) -> Option<&'static str> {
        self.controls()
            .into_iter()
            .find(|(_, h)| h.is_focused(window))
            .map(|(name, _)| name)
    }

    /// Whether the keyboard is on the viewer or one of its controls.
    pub fn is_focused_inside(&self, window: &Window, cx: &gpui::App) -> bool {
        self.focus.contains_focused(window, cx)
    }

    /// The name the viewer is announced by: the file's, or a stand-in.
    pub fn dialog_label(&self, cx: &gpui::App) -> String {
        let l = i18n::gpui::localizer(cx);
        let name = self.current_name().filter(|n| !n.trim().is_empty());
        let name = match name {
            Some(n) => n,
            None => l
                .text(&i18n::LocalizedText::new("web", "file-fallback-name"))
                .into_owned(),
        };
        l.text(&i18n::LocalizedText::new("web", "viewer-dialog").with("name", name))
            .into_owned()
    }

    /// Tab and Shift+Tab move through the controls and wrap: the keyboard
    /// never leaves the viewer for the page behind it.
    fn cycle(&mut self, forward: bool, window: &mut Window, cx: &mut Context<Self>) {
        let controls = self.controls();
        let n = controls.len();
        let at = controls.iter().position(|(_, h)| h.is_focused(window));
        let to = match (at, forward) {
            (None, true) => 0,
            (None, false) => n - 1,
            (Some(i), true) => (i + 1) % n,
            (Some(i), false) => (i + n - 1) % n,
        };
        window.focus(&controls[to].1, cx);
    }

    fn step(&mut self, forward: bool, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let moved = if forward {
            self.gallery.step_next()
        } else {
            self.gallery.step_prev()
        };
        if moved {
            // The button just pressed is gone at the end of the gallery: keep
            // the keys in the viewer. Anywhere else the focus stays put.
            let gone = (!self.gallery.has_next() && self.next_focus.is_focused(window))
                || (!self.gallery.has_prev() && self.prev_focus.is_focused(window));
            if gone {
                window.focus(&self.focus, cx);
            }
            self.want(cx);
            cx.notify();
        }
        moved
    }

    fn download(&mut self, cx: &mut Context<Self>) {
        if let Some(item) = self.gallery.current() {
            let file = item.file.clone();
            self.session
                .update(cx, |s, cx| s.save_file_in_viewer(&file, cx));
        }
    }
}

impl Render for FileViewer {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let tokens = parla_tokens(&theme);
        // The shared controls read the app palette; the viewer ground is
        // always dark, so they get the viewer's.
        let colors = viewer_colors(theme.colors(), &tokens);
        let l = i18n::gpui::localizer(cx);
        let say = |t: i18n::LocalizedText| l.text(&t).into_owned();
        let this = cx.entity();
        let item = self.gallery.current();
        let name = item.map(|i| i.file.name.to_string()).unwrap_or_default();
        let dialog = self.dialog_label(cx);
        let status = self.status_id();
        let position = say(i18n::LocalizedText::new("web", "viewer-position")
            .with("index", (self.gallery.index() + 1) as i64)
            .with("count", self.gallery.len() as i64));

        let nav = |id: &'static str,
                   icon: IconName,
                   label: String,
                   forward: bool,
                   focus: &FocusHandle| {
            let this = this.clone();
            icon_button(id, icon, label, &colors, move |window, cx| {
                this.update(cx, |v, cx| {
                    v.step(forward, window, cx);
                })
            })
            .track_focus(focus)
            .debug_selector(move || id.to_string())
        };
        let picture = match status {
            None => {
                let ready = item
                    .and_then(|i| components::media_viewer::source(&i.file))
                    .and_then(|s| self.cache.state(&s));
                match ready {
                    Some(ViewerState::Ready(i)) => div()
                        .id("file-viewer-image")
                        .role(gpui::Role::Image)
                        .aria_label(dialog_name(&name, &say))
                        .size_full()
                        .child(
                            img(i.image.clone())
                                .size_full()
                                .object_fit(ObjectFit::Contain),
                        )
                        .into_any_element(),
                    _ => div().into_any_element(),
                }
            }
            Some(id) => {
                let failed = id == "viewer-failed";
                let text = match id {
                    "viewer-failed" => say(i18n::LocalizedText::new("web", "viewer-failed")),
                    "viewer-no-preview" => {
                        say(i18n::LocalizedText::new("web", "viewer-no-preview"))
                    }
                    _ => say(i18n::LocalizedText::new("web", "viewer-loading")),
                };
                let this_status = this.clone();
                div()
                    .id("file-viewer-status")
                    .debug_selector(|| "file-viewer-status".to_string())
                    .role(gpui::Role::Status)
                    .aria_label(text.clone())
                    .w_full()
                    .max_w(metrics::LAYOUT_MEDIA_WIDTH)
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap(metrics::SPACE_5)
                    .text_center()
                    .text_size(metrics::FONT_SIZE_SM)
                    .text_color(tokens.viewer_muted)
                    .when(id != "viewer-loading", |d| {
                        d.child(
                            Icon::new(if failed {
                                IconName::Alert
                            } else {
                                IconName::Download
                            })
                            .size(metrics::ICON_SIZE_LG)
                            .color(tokens.viewer_muted),
                        )
                    })
                    .child(div().child(text))
                    .when(id != "viewer-loading", |d| {
                        d.child(on_activate_app(
                            button(
                                "file-viewer-status-download",
                                say(i18n::LocalizedText::new("web", "viewer-download")),
                                ButtonKind::Secondary,
                                true,
                                &colors,
                            )
                            .track_focus(&self.status_focus)
                            .debug_selector(|| "file-viewer-status-download".to_string()),
                            move |_, cx| this_status.update(cx, |v, cx| v.download(cx)),
                        ))
                    })
                    .into_any_element()
            }
        };

        let this_close = this.clone();
        let this_download = this.clone();
        let notice = self.notice.clone().and_then(|n| match n {
            FileNotice::Error(t) => Some(say(t)),
            FileNotice::Downloaded(_) => None,
        });
        let session_dismiss = self.session.clone();
        div()
            .id("file-viewer")
            .debug_selector(|| "file-viewer".to_string())
            .role(gpui::Role::Dialog)
            .aria_label(dialog)
            .key_context("FileViewer")
            .track_focus(&self.focus)
            .on_key_down(cx.listener(|this, ev: &gpui::KeyDownEvent, window, cx| {
                let forward = match ev.keystroke.key.as_str() {
                    "tab" => {
                        this.cycle(!ev.keystroke.modifiers.shift, window, cx);
                        cx.stop_propagation();
                        return;
                    }
                    "right" => true,
                    "left" => false,
                    _ => return,
                };
                // At the ends the key stays the browser's.
                if this.step(forward, window, cx) {
                    cx.stop_propagation();
                }
            }))
            .size_full()
            .flex()
            .flex_col()
            .bg(tokens.viewer_bg)
            .text_color(tokens.viewer_text)
            .child(
                div()
                    .h(metrics::LAYOUT_MEDIA_VIEWER_HEADER)
                    .flex_none()
                    .px(metrics::SPACE_8)
                    .flex()
                    .items_center()
                    .gap(metrics::SPACE_5)
                    .border_b_1()
                    .border_color(tokens.viewer_border)
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_size(metrics::FONT_SIZE_SM)
                            .font_weight(metrics::FONT_WEIGHT_SEMIBOLD)
                            .child(name),
                    )
                    .child(
                        div()
                            .flex_none()
                            .text_size(metrics::FONT_SIZE_XS)
                            .text_color(tokens.viewer_muted)
                            .child(position),
                    )
                    .child(
                        icon_button(
                            "file-viewer-download",
                            IconName::Download,
                            say(i18n::LocalizedText::new("web", "viewer-download")),
                            &colors,
                            move |_, cx| this_download.update(cx, |v, cx| v.download(cx)),
                        )
                        .track_focus(&self.download_focus)
                        .debug_selector(|| "file-viewer-download".to_string()),
                    )
                    .child(
                        icon_button(
                            "file-viewer-close",
                            IconName::X,
                            say(i18n::LocalizedText::new("web", "viewer-close")),
                            &colors,
                            move |_, cx| {
                                this_close.update(cx, |_, cx| cx.emit(FileViewerEvent::Close))
                            },
                        )
                        .track_focus(&self.close_focus)
                        .debug_selector(|| "file-viewer-close".to_string()),
                    ),
            )
            .children(notice.map(|text| {
                div()
                    .id("file-viewer-notice")
                    .debug_selector(|| "file-viewer-notice".to_string())
                    .role(gpui::Role::Status)
                    .aria_label(text.clone())
                    .flex_none()
                    .px(metrics::SPACE_8)
                    .py(metrics::SPACE_4)
                    .flex()
                    .items_center()
                    .gap(metrics::SPACE_5)
                    .border_b_1()
                    .border_color(tokens.viewer_border)
                    .text_size(metrics::FONT_SIZE_SM)
                    .child(div().flex_1().min_w_0().child(text))
                    .child(
                        icon_button(
                            "file-viewer-notice-dismiss",
                            IconName::X,
                            say(i18n::LocalizedText::new("web", "viewer-notice-dismiss")),
                            &colors,
                            move |_, cx| {
                                session_dismiss.update(cx, |s, cx| s.dismiss_viewer_notice(cx))
                            },
                        )
                        .debug_selector(|| "file-viewer-notice-dismiss".to_string()),
                    )
            }))
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .items_center()
                    .gap(metrics::SPACE_5)
                    .p(metrics::SPACE_8)
                    .bg(tokens.viewer_stage)
                    .child(
                        div()
                            .w(metrics::LAYOUT_MEDIA_VIEWER_NAV)
                            .flex_none()
                            .children(self.gallery.has_prev().then(|| {
                                nav(
                                    "file-viewer-prev",
                                    IconName::ChevLeft,
                                    say(i18n::LocalizedText::new("web", "viewer-prev")),
                                    false,
                                    &self.prev_focus,
                                )
                            })),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .h_full()
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(picture),
                    )
                    .child(
                        div()
                            .w(metrics::LAYOUT_MEDIA_VIEWER_NAV)
                            .flex_none()
                            .children(self.gallery.has_next().then(|| {
                                nav(
                                    "file-viewer-next",
                                    IconName::ChevRight,
                                    say(i18n::LocalizedText::new("web", "viewer-next")),
                                    true,
                                    &self.next_focus,
                                )
                            })),
                    ),
            )
    }
}

/// The name an image is announced by.
fn dialog_name(name: &str, say: &dyn Fn(i18n::LocalizedText) -> String) -> String {
    if name.trim().is_empty() {
        say(i18n::LocalizedText::new("web", "file-fallback-name"))
    } else {
        name.to_string()
    }
}

impl Shell {
    /// The open viewer, if any.
    pub fn viewer(&self) -> Option<&Entity<FileViewer>> {
        self.viewer.as_ref()
    }

    /// Opens the viewer on `gallery` over the window; settings and any other
    /// overlay give way to it.
    pub(super) fn open_viewer(
        &mut self,
        gallery: Gallery,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.settings = None;
        let viewer = cx.new(|cx| FileViewer::new(self.session.clone(), gallery, cx));
        let sub = cx.subscribe_in(
            &viewer,
            window,
            |this, _, ev: &FileViewerEvent, window, cx| match ev {
                FileViewerEvent::Close => this.close_viewer(window, cx),
            },
        );
        let focus = viewer.read(cx).focus.clone();
        self.set_overlay(Some((viewer.clone().into(), focus)), window, cx);
        self.viewer = Some(viewer);
        self.viewer_sub = Some(sub);
        self.session.update(cx, |s, cx| s.set_viewer_open(true, cx));
    }

    /// Where the keyboard goes back to when the open overlay closes.
    pub fn restore_target(&self) -> Option<FocusHandle> {
        self.restore_focus.clone()
    }

    /// Forgets the open viewer (the overlay slot is the caller's).
    pub(super) fn drop_viewer(&mut self, cx: &mut Context<Self>) {
        if self.viewer.take().is_some() {
            self.viewer_sub = None;
            self.session
                .update(cx, |s, cx| s.set_viewer_open(false, cx));
        }
    }

    /// Closes the viewer and gives the keyboard back to where it came from;
    /// to the composer when that is gone or there was none.
    pub(super) fn close_viewer(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.viewer.is_none() {
            return;
        }
        let opener = self.restore_focus.clone();
        self.set_overlay(None, window, cx);
        if !opener.is_some_and(|h| h.is_focused(window)) {
            self.focus_composer(window, cx);
        }
    }

    /// Puts the keyboard in the open conversation's composer.
    pub(super) fn focus_composer(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(p) = &self.pane {
            let handle = p.composer.read(cx).focus_handle(cx);
            window.focus(&handle, cx);
        }
    }

    /// Opens the viewer the session was asked for, if a click asked.
    pub(super) fn take_viewer_request(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.session.read(cx).media_requested() {
            return;
        }
        if let Some(g) = self.session.update(cx, |s, _| s.take_media_request()) {
            self.open_viewer(g, window, cx);
        }
    }
}
