//! A canvas, read-only: its title and body through the rich-text renderer, in
//! a scrollable column of readable width, with Open in browser when the
//! provider gives a link to edit it there. Used by the conversation's Canvas
//! tab and by the canvas viewer window. The canvas is read once when the view
//! opens (and again on Retry); nothing is cached beyond the view.

use domain::{Canvas, ConversationId, FileId, RichText};
use std::rc::Rc;

use gpui::{
    App, Context, Entity, FocusHandle, IntoElement, Render, ScrollHandle, SharedString, Window,
    div, prelude::*,
};
use themes::ActiveTheme;
use themes::metrics::{
    ICON_SIZE_LG, LAYOUT_CANVAS_MAX_W, SPACE_2, SPACE_4, SPACE_6, SPACE_7, font_size_2xl,
    font_weight_semibold,
};

use crate::icon::{Icon, IconName};
use crate::rich_text::{
    CodeHighlights, OpenConversation, OpenUrl, OpenUser, RichColors, RichTextCx,
    open_link_external, render_rich_text,
};
use crate::timeline::TimelineSource;

/// Answers a canvas read: the canvas, or why it failed. Runs on the main
/// thread.
pub type CanvasDone = Box<dyn FnOnce(Result<Canvas, CanvasError>, &mut App)>;

/// Why a canvas read failed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CanvasError {
    /// The body is over the provider's cap; a retry would fail the same way.
    TooLarge,
    /// Anything else (offline, expired, gone): worth a retry.
    Failed,
}

/// Answers a [`CanvasSource::load_conversation_canvas`] call.
pub type CanvasIdDone = Box<dyn FnOnce(Option<FileId>, &mut App)>;

/// What a canvas view needs from the session, beyond rendering rich text.
pub trait CanvasSource: TimelineSource + 'static {
    /// Reads canvas `id`, then calls `done` (not inside this call).
    fn load_canvas(&mut self, id: FileId, done: CanvasDone, cx: &mut App);
    /// Asks which canvas conversation `c` has, then calls `done` (`None`: it
    /// has none, or the answer failed). Asked only where the provider has
    /// canvases.
    fn load_conversation_canvas(&mut self, c: ConversationId, done: CanvasIdDone, cx: &mut App);
}

/// Where the canvas is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CanvasLoad {
    Loading,
    Failed,
    /// Over the size cap: shown as such, with no Retry.
    TooLarge,
    Ready,
}

pub struct CanvasView<S: CanvasSource> {
    session: Entity<S>,
    id: FileId,
    load: CanvasLoad,
    canvas: Option<Canvas>,
    /// The title and the browser link as shown, built when the canvas lands.
    title: SharedString,
    open_label: Option<SharedString>,
    /// Bumped on each load so an answer for an older one is dropped.
    generation: u64,
    open_url: Option<OpenUrl>,
    /// A mention opens its conversation or profile through the session; built
    /// once, not per frame.
    open_conversation: OpenConversation,
    open_user: OpenUser,
    /// The highlighted code blocks of the canvas shown: one entry per block,
    /// replaced when the canvas is read again, dropped with the view.
    code: Rc<CodeHighlights>,
    scroll: ScrollHandle,
    focus: FocusHandle,
}

impl<S: CanvasSource> CanvasView<S> {
    /// A view that reads canvas `id` now. Links open through `open_url` (the
    /// app's link opener), else the platform's.
    pub fn new(
        session: Entity<S>,
        id: FileId,
        open_url: Option<OpenUrl>,
        cx: &mut Context<Self>,
    ) -> Self {
        let for_conversation = session.clone();
        let for_user = session.clone();
        let open_conversation: OpenConversation = Rc::new(move |id, _, cx| {
            for_conversation.update(cx, |s, cx| s.open_conversation(id, cx))
        });
        let open_user: OpenUser =
            Rc::new(move |user, _, cx| for_user.update(cx, |s, cx| s.open_profile(user, cx)));
        let mut this = Self {
            session,
            id,
            load: CanvasLoad::Loading,
            canvas: None,
            title: SharedString::default(),
            open_label: None,
            generation: 0,
            open_url,
            open_conversation,
            open_user,
            code: Rc::new(CodeHighlights::default()),
            scroll: ScrollHandle::new(),
            focus: cx.focus_handle().tab_stop(true),
        };
        this.reload(cx);
        this
    }

    pub fn load(&self) -> CanvasLoad {
        self.load
    }

    /// The canvas shown, once read.
    pub fn canvas(&self) -> Option<&Canvas> {
        self.canvas.as_ref()
    }

    /// The canvas title, once it is read (the window title follows it).
    pub fn title(&self) -> Option<&SharedString> {
        (self.load == CanvasLoad::Ready).then_some(&self.title)
    }

    pub fn focus_handle(&self) -> FocusHandle {
        self.focus.clone()
    }

    /// What a click on a mention in the body calls: open the conversation,
    /// open the profile.
    pub fn mention_actions(&self) -> (OpenConversation, OpenUser) {
        (self.open_conversation.clone(), self.open_user.clone())
    }

    /// Reads the canvas again (on open, or Retry).
    pub fn reload(&mut self, cx: &mut Context<Self>) {
        self.generation += 1;
        let generation = self.generation;
        self.load = CanvasLoad::Loading;
        let this = cx.weak_entity();
        // The host may answer while it is itself being updated; take the
        // answer on the next cycle.
        let done: CanvasDone = Box::new(move |r, cx| {
            cx.defer(move |cx| {
                this.update(cx, |v, cx| v.answered(generation, r, cx)).ok();
            });
        });
        let id = self.id.clone();
        self.session.update(cx, |s, cx| s.load_canvas(id, done, cx));
        cx.notify();
    }

    fn answered(
        &mut self,
        generation: u64,
        r: Result<Canvas, CanvasError>,
        cx: &mut Context<Self>,
    ) {
        if generation != self.generation {
            return;
        }
        match r {
            Ok(c) => {
                self.title = if c.title.is_empty() {
                    SharedString::from(t!(cx, "canvas-untitled").into_owned())
                } else {
                    SharedString::from(c.title.to_string())
                };
                self.open_label = c
                    .web_url
                    .is_some()
                    .then(|| SharedString::from(t!(cx, "canvas-open-browser").into_owned()));
                self.canvas = Some(c);
                self.code = Rc::new(CodeHighlights::default());
                self.load = CanvasLoad::Ready;
            }
            Err(e) => {
                self.canvas = None;
                self.load = match e {
                    CanvasError::TooLarge => CanvasLoad::TooLarge,
                    CanvasError::Failed => CanvasLoad::Failed,
                };
            }
        }
        cx.notify();
    }

    fn open_in_browser(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(url) = self.canvas.as_ref().and_then(|c| c.web_url.clone()) else {
            return;
        };
        open_link_external(&url, &self.open_url, window, cx);
    }

    fn body(&self, rt: &RichText, cx: &App) -> gpui::AnyElement {
        let s = self.session.read(cx);
        let mut rcx = RichTextCx::new(
            s,
            RichColors::from_theme(cx.theme()),
            i18n::gpui::localizer(cx),
            crate::time_zone(cx),
        );
        rcx.on_open_url = self.open_url.clone();
        rcx.on_open_conversation = Some(self.open_conversation.clone());
        rcx.on_open_user = Some(self.open_user.clone());
        rcx.code = Some(&self.code);
        rcx.code_font = crate::live_settings::code_font(cx);
        if media::has_image_cache(cx) {
            rcx.image = Some(&media::image_hook);
            rcx.emoji = Some(&media::emoji_hook);
        }
        render_rich_text(rt, &rcx)
    }
}

impl<S: CanvasSource> gpui::Focusable for CanvasView<S> {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl<S: CanvasSource> Render for CanvasView<S> {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let colors = *theme.colors();
        let root = div()
            .id("canvas-view")
            .debug_selector(|| "canvas-view".into())
            .track_focus(&self.focus)
            .key_context("CanvasView")
            .flex()
            .flex_col()
            .size_full()
            .bg(colors.editor_background);
        match (self.load, &self.canvas) {
            (CanvasLoad::Loading, _) => root.child(crate::load_state::skeleton(
                "canvas-loading",
                3,
                t!(cx, "canvas-loading").into_owned(),
                cx,
            )),
            (CanvasLoad::TooLarge, _) => root.child(crate::load_state::load_notice(
                "canvas-too-large",
                t!(cx, "canvas-too-large-title").into_owned(),
                t!(cx, "canvas-too-large-hint").into_owned(),
                cx,
            )),
            (CanvasLoad::Failed, _) | (CanvasLoad::Ready, None) => {
                root.child(crate::load_state::load_error(
                    "canvas-error",
                    "canvas-retry",
                    t!(cx, "canvas-load-error-title").into_owned(),
                    t!(cx, "canvas-load-error-hint").into_owned(),
                    t!(cx, "load-retry").into_owned(),
                    cx,
                    |this: &mut Self, _, cx| this.reload(cx),
                ))
            }
            (CanvasLoad::Ready, Some(canvas)) => {
                let body = self.body(&canvas.body, cx);
                let open = self.open_label.clone().map(|label| {
                    crate::controls::on_activate_app(
                        crate::controls::small_button_with_icon(
                            "canvas-open-browser",
                            IconName::External,
                            label,
                            crate::controls::ButtonKind::Secondary,
                            &colors,
                        )
                        .flex_none()
                        .debug_selector(|| "canvas-open-browser".into()),
                        {
                            let this = cx.entity();
                            move |window, cx| this.update(cx, |v, cx| v.open_in_browser(window, cx))
                        },
                    )
                });
                root.child(
                    div()
                        .id("canvas-scroll")
                        .track_scroll(&self.scroll)
                        .overflow_y_scroll()
                        .flex_1()
                        .min_h_0()
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .gap(SPACE_6)
                                .w_full()
                                .max_w(LAYOUT_CANVAS_MAX_W)
                                .mx_auto()
                                .px(SPACE_7)
                                .py(SPACE_7)
                                .child(
                                    div()
                                        .flex()
                                        .items_start()
                                        .gap(SPACE_4)
                                        .child(
                                            Icon::new(IconName::File)
                                                .size(ICON_SIZE_LG)
                                                .color(colors.text_muted),
                                        )
                                        .child(
                                            div()
                                                .debug_selector(|| "canvas-title".into())
                                                .flex_1()
                                                .min_w_0()
                                                .text_size(font_size_2xl())
                                                .font_weight(font_weight_semibold())
                                                .text_color(colors.text)
                                                .child(self.title.clone()),
                                        )
                                        .children(open),
                                )
                                .child(div().pb(SPACE_2).child(body)),
                        ),
                )
            }
        }
    }
}
