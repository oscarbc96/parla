//! The canvas viewer window: a canvas file from a message or the Files tab,
//! read-only. One window at a time, reused for the next canvas. Esc closes
//! it; switching workspace, signing out and the idle lock close it too. The
//! canvas is read through the workspace that owns it and kept only while the
//! window is open.

use gpui::{
    App, AppContext as _, Bounds, Context, Entity, Global, IntoElement, KeyDownEvent, Render,
    WeakEntity, Window, WindowHandle, div, prelude::*, size,
};
use themes::ActiveTheme as _;
use themes::metrics as m;

use components::canvas_view::{CanvasDone, CanvasError, CanvasIdDone, CanvasSource, CanvasView};
use components::{Icon, IconName};
use domain::{ConversationId, FileId};

use crate::session::WorkspaceSession;

impl CanvasSource for WorkspaceSession {
    fn load_canvas(&mut self, id: FileId, done: CanvasDone, cx: &mut App) {
        let p = self.provider.clone();
        self.defer_to(cx, move |s, cx| {
            // Exactly one of the two endings answers.
            let done = std::rc::Rc::new(std::cell::RefCell::new(Some(done)));
            let lost = done.clone();
            s.run_or(
                cx,
                async move {
                    p.canvas(&id).await.map_err(|e| match e {
                        domain::ProviderError::TooLarge => CanvasError::TooLarge,
                        _ => CanvasError::Failed,
                    })
                },
                move |_, r, cx| {
                    if let Some(d) = done.borrow_mut().take() {
                        d(r, cx);
                    }
                },
                move |_, cx| {
                    if let Some(d) = lost.borrow_mut().take() {
                        d(Err(CanvasError::Failed), cx);
                    }
                },
            );
        });
    }

    fn load_conversation_canvas(&mut self, c: ConversationId, done: CanvasIdDone, cx: &mut App) {
        let p = self.provider.clone();
        self.defer_to(cx, move |s, cx| {
            let done = std::rc::Rc::new(std::cell::RefCell::new(Some(done)));
            let lost = done.clone();
            s.run_or(
                cx,
                async move { p.conversation_canvas(&c).await.ok().flatten() },
                move |_, r, cx| {
                    if let Some(d) = done.borrow_mut().take() {
                        d(r, cx);
                    }
                },
                move |_, cx| {
                    if let Some(d) = lost.borrow_mut().take() {
                        d(None, cx);
                    }
                },
            );
        });
    }
}

/// Opens a link of a canvas: a web link in the browser; a link into the chat
/// app that Parla cannot open goes back to the app that had the scheme.
fn open_link(url: &str, cx: &mut App) {
    match crate::links::resolve_url(url, cx) {
        crate::links::ResolvedLink::OpenBrowser(u) => cx.open_url(&u),
        crate::links::ResolvedLink::Ignored => {
            crate::link_handler::LinkHandlers::forward_unhandled(url, cx);
        }
        // A permalink to a message or thread: the main window shows it.
        crate::links::ResolvedLink::Jump { .. } | crate::links::ResolvedLink::OpenThread { .. } => {
            crate::links::open_in_main_window(url.to_string(), cx);
        }
    }
}

/// The window's root: a titlebar strip over the canvas.
pub struct CanvasViewer {
    /// Keeps the window buttons centred in the header.
    lights: crate::titlebar::Lights,
    view: Entity<CanvasView<WorkspaceSession>>,
    /// The "Canvas" fallback, until the canvas is read.
    title: gpui::SharedString,
    /// The title last given to the window.
    shown: gpui::SharedString,
    focus: gpui::FocusHandle,
    _sub: gpui::Subscription,
    _view_sub: gpui::Subscription,
}

fn window_title(cx: &App) -> gpui::SharedString {
    i18n::gpui::localizer(cx)
        .format("components", "canvas-viewer-title", None)
        .into_owned()
        .into()
}

impl CanvasViewer {
    fn new(session: Entity<WorkspaceSession>, id: FileId, cx: &mut Context<Self>) -> Self {
        let open_url: components::rich_text::OpenUrl =
            std::rc::Rc::new(|url: String, _: &mut Window, cx: &mut App| open_link(&url, cx));
        let view = cx.new(|cx| CanvasView::new(session, id, Some(open_url), cx));
        let on_locale = cx.observe_global::<i18n::gpui::I18n>(|v, cx| {
            v.title = window_title(cx);
            cx.notify();
        });
        // The title follows the canvas once it is read.
        let on_view = cx.observe(&view, |_, _, cx| cx.notify());
        Self {
            view,
            lights: Default::default(),
            title: window_title(cx),
            shown: gpui::SharedString::default(),
            focus: cx.focus_handle(),
            _sub: on_locale,
            _view_sub: on_view,
        }
    }

    fn on_key(&mut self, ev: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        if ev.keystroke.key == "escape" {
            cx.stop_propagation();
            window.remove_window();
        }
    }
}

impl Render for CanvasViewer {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.lights.follow(window);
        let title = self
            .view
            .read(cx)
            .title()
            .cloned()
            .unwrap_or_else(|| self.title.clone());
        if self.shown != title {
            window.set_window_title(&title);
            self.shown = title.clone();
        }
        let colors = *cx.theme().colors();
        let tokens = themes::parla_tokens(cx.theme());
        let (ui_family, ui_size) = components::live_settings::ui_font(cx);
        let left = if cfg!(target_os = "macos") {
            m::LAYOUT_TITLEBAR_LIGHTS
        } else {
            m::SPACE_6
        };
        let header = crate::titlebar::draggable(
            div()
                .flex()
                .flex_none()
                .items_center()
                .gap(m::SPACE_5)
                .h(m::layout_titlebar())
                .pl(left)
                .pr(m::SPACE_5)
                .bg(colors.background)
                .border_b(m::border_width_hairline())
                .border_color(tokens.border_subtle),
        )
        .child(
            Icon::new(IconName::File)
                .size(m::ICON_SIZE_SM)
                .color(colors.text_muted),
        )
        .child(
            div()
                .debug_selector(|| "canvas-viewer-title".into())
                .text_size(m::font_size_sm())
                .font_weight(m::font_weight_semibold())
                .truncate()
                .child(title),
        );
        div()
            .id("canvas-viewer")
            .debug_selector(|| "canvas-viewer".into())
            .track_focus(&self.focus)
            .key_context("CanvasViewer")
            .on_key_down(cx.listener(Self::on_key))
            .flex()
            .flex_col()
            .size_full()
            .bg(colors.background)
            .text_color(colors.text)
            .font_family(ui_family)
            .text_size(ui_size)
            .child(header)
            .child(div().flex_1().min_h_0().child(self.view.clone()))
    }
}

/// The open viewer window, reused for the next canvas, and the workspace the
/// canvas belongs to.
#[derive(Default)]
struct OpenCanvas(
    Option<WindowHandle<CanvasViewer>>,
    Option<settings::WorkspaceKey>,
);

impl Global for OpenCanvas {}

/// The window was asked for and is still opening.
#[derive(Default)]
struct OpeningCanvas(
    components::open_window::Opening,
    Option<settings::WorkspaceKey>,
);

impl Global for OpeningCanvas {}

/// The viewer window, when one is open.
pub fn open_window(cx: &App) -> Option<WindowHandle<CanvasViewer>> {
    cx.try_global::<OpenCanvas>().and_then(|o| o.0)
}

/// Closes the viewer (workspace switch, sign-out, workspace removal, idle lock).
pub fn close(cx: &mut App) {
    cx.default_global::<OpeningCanvas>().0.cancel();
    if let Some(h) = open_window(cx) {
        let _ = h.update(cx, |_, window, _| window.remove_window());
        cx.set_global(OpenCanvas(None, None));
    }
}

/// Closes the viewer when it shows a canvas of `ws` (or of an unknown
/// workspace).
pub fn close_for(ws: &settings::WorkspaceKey, cx: &mut App) {
    let opening = cx.default_global::<OpeningCanvas>();
    if opening.0.busy() && opening.1.as_ref().is_none_or(|k| k == ws) {
        opening.0.cancel();
    }
    let shown = cx.try_global::<OpenCanvas>().and_then(|o| o.1.clone());
    if shown.is_none_or(|k| &k == ws) {
        close(cx);
    }
}

/// Opens the viewer on canvas `id` of `session`, or shows it in the window
/// already open.
pub fn open(session: WeakEntity<WorkspaceSession>, id: FileId, cx: &mut App) {
    let Some(strong) = session.upgrade() else {
        return;
    };
    let ws = Some(strong.read(cx).provider.workspace().clone());
    // The window is replaced rather than re-pointed: a canvas is cheap to
    // read and the old one's state goes with its window.
    close(cx);
    let bounds = Bounds::centered(
        None,
        size(m::LAYOUT_WINDOW_MEDIA_WIDTH, m::LAYOUT_WINDOW_MEDIA_HEIGHT),
        cx,
    );
    let opening = cx.default_global::<OpeningCanvas>();
    let rid = opening.0.begin();
    opening.1 = ws.clone();
    components::open_window::open_then(
        cx,
        crate::window_options::canvas_viewer(bounds),
        move |window, cx| {
            let v = cx.new(|cx| CanvasViewer::new(strong, id, cx));
            let focus = v.read(cx).focus.clone();
            window.focus(&focus, cx);
            v
        },
        move |opened, cx| {
            if !cx.default_global::<OpeningCanvas>().0.finish(rid) {
                if let Some(h) = opened {
                    let _ = h.update(cx, |_, window, _| window.remove_window());
                }
                return;
            }
            cx.set_global(OpenCanvas(opened, ws));
        },
    );
}
