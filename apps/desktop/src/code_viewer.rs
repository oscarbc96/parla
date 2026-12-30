//! The code viewer window: a snippet or a code file from a conversation with line numbers,
//! syntax colours, its language, Wrap, Line numbers, Copy, Download, Open in
//! editor, Jump to message and find (Cmd+F; Enter in the find field or Cmd+G for the next
//! match, Shift with either for the previous). One window at a time, reused for
//! the next file. Esc closes find, then the window; switching workspace,
//! signing out and the idle lock close it too. An HTML file opens rendered,
//! in the locked-down view of `crate::html_preview`, with a Preview / Code
//! choice; where there is none it opens as code and says so. Its remote
//! images, styles and fonts load only for the file on show, after the reader
//! asked and was told what the sender learns from it.
//!
//! The text comes from the provider's preview when that is the whole file, else
//! the whole file is fetched once through the fetcher of the workspace that
//! owns it (at most [`MAX_CODE_BYTES`]), decoded in place and kept only while
//! the window is open; nothing is written to disk except the private copies
//! "Open in editor" hands to the user's editor, deleted with the window. Opening another file or
//! closing the window drops the fetch, which aborts its download. Only the
//! lines on screen are laid out; each drawn line is built once and kept in a
//! cache of [`LINE_CACHE_MAX`] lines, and labels are built when the state
//! changes, never in `render`. Find scans off the UI thread and drops stale
//! results.

use std::collections::HashMap;
use std::ops::Range;
use std::rc::Rc;
use std::sync::Arc;

use ::media::{MediaError, MediaFetcher};
use components::code_viewer::{
    CodeDoc, Find, Indent, LineEnding, MAX_CODE_BYTES, merge_styles, whole_preview,
};
use components::controls::{on_activate_app, ring};
use components::media_viewer::{Gallery, ViewerItem};
use components::plugin_web::WebBody;
use components::settings_controls::{segment, segmented_group};
use components::text_input::{TextInput, TextInputEvent};
use components::{Icon, IconName};
use domain::{FileRef, ImageRef, MessageId};
use gpui::{
    AnyElement, App, AppContext as _, Bounds, Context, Div, Entity, FocusHandle, Focusable as _,
    Global, HighlightStyle, Hsla, IntoElement, KeyDownEvent, ListAlignment,
    ListHorizontalSizingBehavior, ListState, MouseButton, Render, ScrollStrategy, SharedString,
    Stateful, StyledText, Subscription, Task, UniformListScrollHandle, Window, WindowHandle, div,
    list, prelude::*, size, uniform_list,
};
use themes::metrics as m;
use themes::{ActiveTheme as _, ParlaTokens, ThemeColors};

use crate::html_preview::{self, RemoteContent};

/// What the viewer asks of the workspace it was opened from.
pub trait CodeHost {
    /// Saves the file into the downloads folder.
    fn download(&self, file: &FileRef, cx: &mut App);
    /// Shows `message` in the main window.
    fn open_in_channel(&self, _message: &MessageId, _cx: &mut App) {}
    /// Fetches through the workspace that owns the file (its provider and
    /// credentials). `None`: the file cannot be fetched.
    fn fetcher(&self, _cx: &App) -> Option<Arc<dyn MediaFetcher>> {
        None
    }
    /// The workspace the file belongs to.
    fn workspace(&self, _cx: &App) -> Option<settings::WorkspaceKey> {
        None
    }
}

impl CodeHost for gpui::WeakEntity<crate::session::WorkspaceSession> {
    fn download(&self, file: &FileRef, cx: &mut App) {
        let _ = self.update(cx, |s, cx| s.download(file, cx));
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

    fn fetcher(&self, cx: &App) -> Option<Arc<dyn MediaFetcher>> {
        let provider = self.upgrade()?.read(cx).provider.clone();
        Some(Arc::new(crate::media::Fetcher::new(
            provider,
            crate::runtime::handle(cx),
        )))
    }
}

/// Where the text is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Load {
    /// The whole file is being fetched; the preview shows meanwhile.
    Loading,
    Ready,
    /// The fetch failed; the preview, if any, shows.
    Failed,
    /// Over [`MAX_CODE_BYTES`]: download it instead.
    TooLarge,
    /// The bytes are not text.
    NotText,
}

/// What the body of the window shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum View {
    /// The numbered lines.
    Code,
    /// An HTML file, rendered.
    Preview,
    /// An HTML file still loading: nothing is rendered from part of it.
    PreviewLoading,
}

/// Lines laid out past the window's edge in the wrapped view.
const WRAP_OVERDRAW_LINES: f32 = 20.0;

/// Drawn lines kept built; the least recently drawn goes first.
pub const LINE_CACHE_MAX: usize = 256;

/// One drawn line, built once: its text, styles and number.
struct Line {
    text: SharedString,
    styles: Vec<(Range<usize>, HighlightStyle)>,
    number: SharedString,
}

/// The colours a built line depends on; a theme or accent change rebuilds.
type Palette = ([Hsla; 9], themes::Syntax);

fn palette(colors: &ThemeColors, t: &ParlaTokens) -> Palette {
    let colours = [
        colors.text,
        t.code_keyword,
        t.code_string,
        t.code_function,
        t.code_comment,
        t.code_number,
        t.code_type,
        t.signal_soft,
        t.signal,
    ];
    (colours, t.syntax)
}

/// Drawn lines by index, bounded to [`LINE_CACHE_MAX`].
#[derive(Default)]
struct LineCache {
    lines: HashMap<usize, (u64, Rc<Line>)>,
    tick: u64,
    palette: Option<Palette>,
    builds: usize,
}

impl LineCache {
    fn clear(&mut self) {
        self.lines.clear();
    }

    fn get(&mut self, ix: usize) -> Option<Rc<Line>> {
        self.tick += 1;
        let tick = self.tick;
        self.lines.get_mut(&ix).map(|(t, l)| {
            *t = tick;
            l.clone()
        })
    }

    fn insert(&mut self, ix: usize, line: Rc<Line>) {
        if self.lines.len() >= LINE_CACHE_MAX
            && let Some(old) = self
                .lines
                .iter()
                .min_by_key(|(_, (t, _))| *t)
                .map(|(k, _)| *k)
        {
            self.lines.remove(&old);
        }
        self.tick += 1;
        self.builds += 1;
        self.lines.insert(ix, (self.tick, line));
    }
}

/// Every string the window shows, built when the state changes.
#[derive(Default)]
struct Labels {
    name: SharedString,
    meta: Option<SharedString>,
    jump: SharedString,
    wrap: SharedString,
    numbers: SharedString,
    copy: SharedString,
    download: SharedString,
    open_editor: SharedString,
    language: Option<SharedString>,
    /// Status bar details of the text: encoding, line ends, indentation.
    encoding: SharedString,
    line_ending: Option<SharedString>,
    indent: Option<SharedString>,
    find_count: SharedString,
    find_count_label: SharedString,
    find_prev: SharedString,
    find_next: SharedString,
    find_close: SharedString,
    find_region: SharedString,
    empty: SharedString,
    note: Option<(&'static str, SharedString)>,
    /// The last "Open in editor" failure.
    editor_error: Option<SharedString>,
    size: Option<SharedString>,
    lines: SharedString,
    code_region: SharedString,
    view: SharedString,
    view_preview: SharedString,
    view_code: SharedString,
    remote: SharedString,
    remote_load: SharedString,
    /// Load, for a screen reader: with what it tells the sender.
    remote_load_aria: SharedString,
    remote_cancel: SharedString,
}

/// The focusable controls, so Tab reaches them and a test can focus one.
struct Controls {
    jump: FocusHandle,
    view_preview: FocusHandle,
    view_code: FocusHandle,
    /// The rendered page: focused, its web view has the keyboard.
    page: FocusHandle,
    remote: FocusHandle,
    remote_load: FocusHandle,
    remote_cancel: FocusHandle,
    wrap: FocusHandle,
    numbers: FocusHandle,
    copy: FocusHandle,
    download: FocusHandle,
    editor: FocusHandle,
}

/// Why "Open in editor" did not open anything.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum EditorError {
    /// The private copy could not be written.
    Copy,
    /// The editor command could not be started.
    Command,
}

/// Copies handed to an editor that one viewer keeps; the oldest is deleted
/// past this.
const EDITOR_COPIES_MAX: usize = 8;

pub struct CodeViewer {
    /// Keeps the window buttons centred in the header.
    lights: crate::titlebar::Lights,
    gallery: Gallery,
    window: gpui::AnyWindowHandle,
    load: Load,
    doc: Option<CodeDoc>,
    find: Find,
    find_open: bool,
    /// Bumped by each search; a result for an older one is dropped.
    find_gen: u64,
    find_task: Option<Task<()>>,
    input: Entity<TextInput>,
    wrap: bool,
    numbers: bool,
    /// This viewer's key in `components::copy_feedback`.
    copy_key: SharedString,
    scroll: UniformListScrollHandle,
    list: ListState,
    focus: FocusHandle,
    controls: Controls,
    host: Rc<dyn CodeHost>,
    fetcher: Option<Arc<dyn MediaFetcher>>,
    code_font: SharedString,
    /// The theme typography the rows were last measured with.
    typography: u64,
    /// Times a settings change made every row be measured again.
    remeasures: usize,
    task: Option<Task<()>>,
    cache: LineCache,
    labels: Labels,
    /// Private copies opened in the user's editor ("Open in editor"), each
    /// deleted with the viewer (or at the next start).
    editor_copies: std::collections::VecDeque<components::external_editor::DraftFile>,
    /// Why the last "Open in editor" did not open; shown in the status bar
    /// until the next attempt.
    editor_error: Option<EditorError>,
    /// The reader wants an HTML file rendered (the default for each file).
    want_preview: bool,
    /// This file's preview did not work out: it shows as code.
    preview_failed: bool,
    /// What the page of this file may load; never kept for the next one.
    remote: RemoteContent,
    /// The status bar says what loading remote content tells the sender, and
    /// asks whether to go on.
    remote_ask: bool,
    /// The rendered page, while it shows; dropping it closes its web view.
    page: Option<WebBody>,
    page_task: Option<Task<()>>,
    _subs: Vec<Subscription>,
}

impl CodeViewer {
    /// A viewer on the current file of `gallery`; fetches the whole file
    /// through `fetcher` when the preview is only part of it.
    pub fn new(
        gallery: Gallery,
        fetcher: Option<Arc<dyn MediaFetcher>>,
        host: Rc<dyn CodeHost>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let input = cx.new(|cx| {
            let mut i = TextInput::new(cx);
            i.set_single_line(true);
            i
        });
        let on_input = cx.subscribe(&input, |v, input, _: &TextInputEvent, cx| {
            let q = input.read(cx).text().to_string();
            v.search(q, cx);
        });
        let on_settings = cx.observe_global::<settings::SettingsStore>(|v, cx| {
            let font = components::live_settings::code_font(cx);
            let typography = themes::typography_generation();
            if font != v.code_font || typography != v.typography {
                v.code_font = font;
                v.typography = typography;
                // Line heights and widths follow the font and text size.
                // Without wrapping the list keeps a pixel offset, so the top
                // line is put back once the rows have their new height.
                if !v.wrap {
                    let top = v.top_line();
                    v.scroll.scroll_to_item_strict(top, ScrollStrategy::Top);
                }
                v.list.remeasure();
                v.remeasures += 1;
                cx.notify();
            }
        });
        let on_locale = cx.observe_global::<i18n::gpui::I18n>(|v, cx| {
            v.relabel(cx);
            cx.notify();
        });
        let control = |cx: &mut Context<Self>| cx.focus_handle().tab_stop(true);
        let controls = Controls {
            jump: control(cx),
            view_preview: control(cx),
            view_code: control(cx),
            page: control(cx),
            remote: control(cx),
            remote_load: control(cx),
            remote_cancel: control(cx),
            wrap: control(cx),
            numbers: control(cx),
            copy: control(cx),
            download: control(cx),
            editor: control(cx),
        };
        let on_page = cx.on_focus(&controls.page, window, |v, _, _| {
            if let Some(page) = &v.page {
                page.focus();
            }
        });
        let mut v = Self {
            gallery,
            window: window.window_handle(),
            load: Load::Loading,
            doc: None,
            find: Find::default(),
            find_open: false,
            find_gen: 0,
            find_task: None,
            input,
            wrap: false,
            numbers: true,
            lights: Default::default(),
            copy_key: SharedString::from(format!("code-viewer-copy-{}", cx.entity_id().as_u64())),
            scroll: UniformListScrollHandle::new(),
            list: ListState::new(
                0,
                ListAlignment::Top,
                m::LAYOUT_CODE_VIEWER_LINE * WRAP_OVERDRAW_LINES,
            ),
            focus: cx.focus_handle(),
            controls,
            host,
            fetcher,
            code_font: components::live_settings::code_font(cx),
            typography: themes::typography_generation(),
            remeasures: 0,
            task: None,
            cache: LineCache::default(),
            labels: Labels::default(),
            editor_copies: std::collections::VecDeque::new(),
            editor_error: None,
            want_preview: true,
            preview_failed: false,
            remote: RemoteContent::Blocked,
            remote_ask: false,
            page: None,
            page_task: None,
            _subs: vec![on_input, on_settings, on_locale, on_page],
        };
        v.load(cx);
        v
    }

    /// Shows another file (one was opened while this window is open), loaded
    /// through `fetcher` and acting through `host`. The fetch in flight, if
    /// any, is dropped.
    pub fn set_gallery(
        &mut self,
        gallery: Gallery,
        fetcher: Option<Arc<dyn MediaFetcher>>,
        host: Rc<dyn CodeHost>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // Another file: the "Copied" mark was about the one before.
        components::copy_feedback::clear(&self.copy_key, cx);
        self.gallery = gallery;
        self.fetcher = fetcher;
        self.host = host;
        self.close_find(window, cx);
        self.load(cx);
        self.leave_undrawn_control(window, cx);
    }

    /// Focus must not stay on a control that is no longer drawn: it goes to
    /// the viewer.
    fn leave_undrawn_control(&self, window: &mut Window, cx: &mut App) {
        let (c, view, choice) = (&self.controls, self.view(cx), self.has_preview(cx));
        let undrawn = [
            (&c.editor, self.load == Load::Ready),
            (&c.wrap, view == View::Code),
            (&c.numbers, view == View::Code),
            (&c.page, view == View::Preview),
            (&c.view_preview, choice),
            (&c.view_code, choice),
            (&c.remote, self.offers_remote(cx)),
            (&c.remote_load, self.remote_ask),
            (&c.remote_cancel, self.remote_ask),
        ];
        if undrawn
            .iter()
            .any(|(h, drawn)| !drawn && h.is_focused(window))
        {
            window.focus(&self.focus, cx);
        }
    }

    /// [`Self::leave_undrawn_control`] after a change that came from a task.
    fn settle_focus(&self, cx: &mut Context<Self>) {
        let (this, window) = (cx.weak_entity(), self.window);
        cx.defer(move |cx| {
            let _ = window.update(cx, |_, window, cx| {
                let _ = this.update(cx, |v, cx| v.leave_undrawn_control(window, cx));
            });
        });
    }

    /// Whether the file is an HTML document, by its name, and not a piece of
    /// one.
    fn is_html(&self) -> bool {
        !self.gallery.excerpt
            && self.item().is_some_and(|it| {
                components::snippet::language_for_name(&it.file.name)
                    .is_some_and(|l| l.id == "html")
            })
    }

    /// Whether the reader can choose between the page and its code.
    fn has_preview(&self, cx: &App) -> bool {
        self.is_html()
            && !self.preview_failed
            && matches!(self.load, Load::Loading | Load::Ready)
            && html_preview::factory(cx).is_some()
    }

    pub fn view(&self, cx: &App) -> View {
        if !self.want_preview || !self.has_preview(cx) {
            View::Code
        } else if self.load == Load::Ready {
            View::Preview
        } else {
            View::PreviewLoading
        }
    }

    /// Shows an HTML file rendered, or its code.
    pub fn set_preview(&mut self, on: bool, window: &mut Window, cx: &mut Context<Self>) {
        if self.want_preview == on {
            return;
        }
        self.want_preview = on;
        if on {
            self.close_find(window, cx);
        }
        self.sync_page(cx);
        self.relabel(cx);
        cx.notify();
    }

    /// Whether the status bar offers to load the page's remote content.
    fn offers_remote(&self, cx: &App) -> bool {
        self.view(cx) == View::Preview && self.remote == RemoteContent::Blocked && !self.remote_ask
    }

    /// Says what loading remote content tells the sender, and asks. Nothing
    /// loads yet.
    pub fn ask_remote(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.offers_remote(cx) {
            return;
        }
        self.remote_ask = true;
        // The question takes the place of an older notice.
        self.editor_error = None;
        // Not on Load: a second press must not answer an unread question.
        window.focus(&self.controls.remote_cancel, cx);
        self.relabel(cx);
        cx.notify();
    }

    /// The answer to [`Self::ask_remote`]. Yes shows this file again in a new
    /// page that may load remote images, styles and fonts.
    pub fn answer_remote(&mut self, load: bool, window: &mut Window, cx: &mut Context<Self>) {
        if !self.remote_ask {
            return;
        }
        self.remote_ask = false;
        if load {
            self.remote = RemoteContent::Allowed;
            self.page = None;
            self.sync_page(cx);
            window.focus(&self.focus, cx);
        } else {
            window.focus(&self.controls.remote, cx);
        }
        self.relabel(cx);
        cx.notify();
    }

    /// Makes the page when it is to show and drops it when not. Its web view
    /// comes with the first paint.
    fn sync_page(&mut self, cx: &mut Context<Self>) {
        if self.view(cx) != View::Preview {
            self.page = None;
            self.page_task = None;
            self.remote_ask = false;
            return;
        }
        if self.page.is_some() {
            return;
        }
        let (Some(doc), Some(make)) = (&self.doc, html_preview::factory(cx)) else {
            return;
        };
        let (html, remote) = (doc.shared_text(), self.remote);
        let (failed, heard) = html_preview::Failed::new();
        self.page = Some(WebBody::new(
            "",
            Rc::new(move |_, window, cx| make(html.clone(), remote, failed.clone(), window, cx)),
        ));
        self.page_task = Some(cx.spawn(async move |this, cx| {
            if heard.await.is_ok() {
                let _ = this.update(cx, |v, cx| {
                    v.preview_failed = true;
                    v.sync_page(cx);
                    v.settle_focus(cx);
                    v.relabel(cx);
                    cx.notify();
                });
            }
        }));
    }

    fn item(&self) -> Option<&ViewerItem> {
        self.gallery.current()
    }

    fn load(&mut self, cx: &mut Context<Self>) {
        // Dropping the task drops the fetch, which aborts its download.
        self.task = None;
        // A launch failure belongs to the file it was for.
        self.editor_error = None;
        self.page = None;
        self.page_task = None;
        self.want_preview = true;
        self.preview_failed = false;
        self.remote = RemoteContent::Blocked;
        self.remote_ask = false;
        let Some(f) = self.item().map(|it| it.file.clone()) else {
            self.set_doc(None, Load::Failed, cx);
            return;
        };
        let name = f.name.clone();
        if whole_preview(&f).is_some()
            && let Some(p) = f.preview.clone()
        {
            // Shares the preview: no copy.
            self.set_doc(Some(CodeDoc::new(p, &name)), Load::Ready, cx);
            return;
        }
        let preview = f.preview.clone().map(|p| CodeDoc::new(p, &name));
        let (Some(url), Some(fetcher)) = (f.download.clone(), self.fetcher.clone()) else {
            self.set_doc(preview, Load::Failed, cx);
            return;
        };
        if f.size > MAX_CODE_BYTES {
            self.set_doc(preview, Load::TooLarge, cx);
            return;
        }
        self.set_doc(preview, Load::Loading, cx);
        self.task = Some(cx.spawn(async move |this, cx| {
            let fetched = fetcher
                .fetch(&ImageRef::Provider(url), MAX_CODE_BYTES)
                .await;
            let parsed = match fetched {
                Ok(bytes) => Ok(cx
                    .background_executor()
                    .spawn(async move { CodeDoc::from_bytes(bytes, &name) })
                    .await),
                Err(e) => Err(e),
            };
            let _ = this.update(cx, |v, cx| {
                match parsed {
                    Ok(Some(doc)) => v.set_doc(Some(doc), Load::Ready, cx),
                    Ok(None) => v.set_load(Load::NotText, cx),
                    Err(MediaError::TooLarge) => v.set_load(Load::TooLarge, cx),
                    Err(_) => v.set_load(Load::Failed, cx),
                }
                v.settle_focus(cx);
            });
        }));
    }

    fn set_load(&mut self, load: Load, cx: &mut Context<Self>) {
        self.load = load;
        self.sync_page(cx);
        self.relabel(cx);
        cx.notify();
    }

    fn set_doc(&mut self, doc: Option<CodeDoc>, load: Load, cx: &mut Context<Self>) {
        self.list.reset(doc.as_ref().map_or(0, |d| d.line_count()));
        self.cache.clear();
        self.doc = doc;
        self.load = load;
        self.sync_page(cx);
        if self.find_open {
            let q = self.find.query().to_string();
            self.search(q, cx);
        }
        self.relabel(cx);
        cx.notify();
    }

    /// The text shown, when there is any.
    pub fn doc(&self) -> Option<&CodeDoc> {
        self.doc.as_ref()
    }

    pub fn load_state(&self) -> Load {
        self.load
    }

    /// Times a settings change made every row be measured again (for tests).
    pub fn remeasured(&self) -> usize {
        self.remeasures
    }

    /// Lines of the text shown (0 with none).
    pub fn line_count(&self) -> usize {
        self.doc.as_ref().map_or(0, |d| d.line_count())
    }

    pub fn wrap(&self) -> bool {
        self.wrap
    }

    pub fn find(&self) -> &Find {
        &self.find
    }

    /// Lines built so far (each is built once until the cache drops it).
    pub fn line_builds(&self) -> usize {
        self.cache.builds
    }

    /// Lines held built.
    pub fn cached_lines(&self) -> usize {
        self.cache.lines.len()
    }

    pub fn focus(&self, window: &mut Window, cx: &mut App) {
        window.focus(&self.focus, cx);
    }

    /// Focuses the control with debug selector `id` (tests).
    #[doc(hidden)]
    pub fn focus_control_for_tests(&self, id: &str, window: &mut Window, cx: &mut App) {
        let c = &self.controls;
        let h = match id {
            "code-viewer-jump" => &c.jump,
            "code-viewer-view-preview" => &c.view_preview,
            "code-viewer-view-code" => &c.view_code,
            "code-viewer-page" => &c.page,
            "code-viewer-remote" => &c.remote,
            "code-viewer-remote-load" => &c.remote_load,
            "code-viewer-remote-cancel" => &c.remote_cancel,
            "code-viewer-wrap" => &c.wrap,
            "code-viewer-numbers" => &c.numbers,
            "code-viewer-copy" => &c.copy,
            "code-viewer-download" => &c.download,
            "code-viewer-open-in-editor" => &c.editor,
            _ => panic!("no control {id}"),
        };
        window.focus(h, cx);
    }

    /// Whether focus is on the viewer itself or on the Open in editor button
    /// (tests).
    #[doc(hidden)]
    pub fn focus_state_for_tests(&self, window: &Window) -> &'static str {
        if self.controls.editor.is_focused(window) {
            "editor"
        } else if self.focus.is_focused(window) {
            "viewer"
        } else {
            "other"
        }
    }

    /// Scrolls line `ix` to the top (tests).
    #[doc(hidden)]
    pub fn scroll_to_line_for_tests(&mut self, ix: usize, cx: &mut Context<Self>) {
        self.reveal(ix, ScrollStrategy::Top);
        cx.notify();
    }

    /// The first line in view (tests).
    #[doc(hidden)]
    pub fn top_line_for_tests(&self) -> usize {
        self.top_line()
    }

    fn top_line(&self) -> usize {
        if self.wrap {
            self.list.logical_scroll_top().item_ix
        } else {
            // `logical_scroll_top_index` is test-support only in gpui; read
            // the same state so release builds compile.
            let state = self.scroll.0.borrow();
            state
                .deferred_scroll_to_item
                .as_ref()
                .map(|d| d.item_index)
                .unwrap_or_else(|| state.base_handle.logical_scroll_top().0)
        }
    }

    pub fn toggle_wrap(&mut self, cx: &mut Context<Self>) {
        let top = self.top_line();
        self.wrap = !self.wrap;
        self.list.reset(self.line_count());
        self.reveal(top, ScrollStrategy::Top);
        cx.notify();
    }

    pub fn toggle_numbers(&mut self, cx: &mut Context<Self>) {
        self.numbers = !self.numbers;
        self.list.remeasure();
        cx.notify();
    }

    /// Puts the whole text on the clipboard.
    pub fn copy_all(&mut self, cx: &mut Context<Self>) {
        let Some(doc) = &self.doc else { return };
        let text = doc.shared_text();
        components::copy_feedback::copy(
            self.copy_key.clone(),
            gpui::ClipboardItem::new_string(text.to_string()),
            cx,
        );
    }

    /// Whether the shown file has a download behind it.
    fn downloadable(&self) -> bool {
        self.item().is_some_and(|it| it.file.download.is_some())
    }

    fn download(&mut self, cx: &mut Context<Self>) {
        if let Some(f) = self
            .item()
            .map(|it| it.file.clone())
            .filter(|f| f.download.is_some())
        {
            self.host.download(&f, cx);
        }
    }

    /// Opens a private copy of the text in the user's editor
    /// (`composer.external_editor`) or the system's default app for its
    /// type. A read-only hand-off: edits there do not come back. Only the
    /// whole file is exported, never a truncated preview. The sender picks
    /// the file name, so the system opener gets an inert one
    /// (`run.command` becomes `run.command.txt`); a real editor keeps the
    /// name. The copy is marked as from the internet, like a download. A
    /// failure to make the copy or to run the editor command shows in the
    /// status bar until the next attempt; the system opener's own failures
    /// are only logged (GPUI does not report them).
    pub fn open_in_editor(&mut self, cx: &mut Context<Self>) {
        use components::external_editor::{DraftFile, open_for_viewing, viewing_file_name};
        if self.load != Load::Ready {
            return;
        }
        self.set_editor_error(None, cx);
        let Some(doc) = &self.doc else { return };
        let setting = components::live_settings::external_editor(cx);
        let name = viewing_file_name(
            &setting,
            &self
                .item()
                .map(|it| it.file.name.to_string())
                .unwrap_or_default(),
        );
        let Some(host) = components::external_editor::host(cx) else {
            return;
        };
        let copy = match DraftFile::create_named(&host.dir, &name, doc.text()) {
            Ok(c) => c,
            Err(e) => {
                crate::log::error(&format!("code viewer: editor copy: {e}"));
                self.set_editor_error(Some(EditorError::Copy), cx);
                return;
            }
        };
        // The system asks before running or opening it.
        if let Err(e) = crate::quarantine::mark(copy.path(), components::now_secs(cx)) {
            crate::log::warn(&format!("could not mark an editor copy: {:?}", e.kind()));
        }
        if let Err(e) = open_for_viewing(&host, &setting, copy.path(), cx) {
            crate::log::error(&format!("code viewer: open in editor: {e}"));
            self.set_editor_error(Some(EditorError::Command), cx);
            return;
        }
        if self.editor_copies.len() >= EDITOR_COPIES_MAX {
            self.editor_copies.pop_front();
        }
        self.editor_copies.push_back(copy);
    }

    /// The words shown when the last "Open in editor" failed (tests).
    pub fn editor_notice(&self) -> Option<&str> {
        self.labels.editor_error.as_deref()
    }

    fn set_editor_error(&mut self, e: Option<EditorError>, cx: &mut Context<Self>) {
        if self.editor_error != e {
            self.editor_error = e;
            self.remote_ask &= e.is_none();
            self.relabel(cx);
            cx.notify();
        }
    }

    fn jump(&mut self, cx: &mut Context<Self>) {
        if let Some(m) = self.item().map(|it| it.message.clone()) {
            self.host.open_in_channel(&m, cx);
        }
    }

    pub fn open_find(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // Find works on the code, and the page would cover its bar.
        if self.view(cx) != View::Code {
            self.set_preview(false, window, cx);
        }
        self.find_open = true;
        let handle = self.input.read(cx).focus_handle(cx);
        window.focus(&handle, cx);
        self.input
            .update(cx, |i, cx| i.select(0..i.text().len(), cx));
        self.relabel(cx);
        cx.notify();
    }

    /// Opens find with `query` typed in (tests and visual baselines).
    pub fn find_text(&mut self, query: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.open_find(window, cx);
        self.input.update(cx, |i, cx| i.set_text(query, cx));
        self.search(query.to_string(), cx);
    }

    pub fn close_find(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.find_open {
            return;
        }
        self.find_open = false;
        self.find_gen += 1;
        self.find_task = None;
        self.find.clear();
        self.cache.clear();
        self.input.update(cx, |i, cx| i.set_text("", cx));
        window.focus(&self.focus, cx);
        self.relabel(cx);
        cx.notify();
    }

    /// Scans for `q` off the UI thread; the result of an older scan is dropped.
    fn search(&mut self, q: String, cx: &mut Context<Self>) {
        self.find_gen += 1;
        let generation = self.find_gen;
        let Some(doc) = self.doc.clone() else {
            self.find.clear();
            self.find_task = None;
            self.cache.clear();
            self.relabel(cx);
            cx.notify();
            return;
        };
        let top = self.top_line();
        let scan = cx.background_executor().spawn(async move {
            let mut f = Find::default();
            f.search_from(&doc, &q, top);
            f
        });
        self.find_task = Some(cx.spawn(async move |this, cx| {
            let found = scan.await;
            let _ = this.update(cx, |v, cx| {
                if v.find_gen != generation {
                    return;
                }
                v.find = found;
                v.cache.clear();
                v.reveal_current();
                v.relabel(cx);
                cx.notify();
            });
        }));
    }

    pub fn find_next(&mut self, cx: &mut Context<Self>) {
        self.find.step_next();
        self.find_moved(cx);
    }

    pub fn find_prev(&mut self, cx: &mut Context<Self>) {
        self.find.step_prev();
        self.find_moved(cx);
    }

    fn find_moved(&mut self, cx: &mut Context<Self>) {
        // The current match's style moves; rebuild the lines on screen.
        self.cache.clear();
        self.reveal_current();
        self.relabel(cx);
        cx.notify();
    }

    fn reveal_current(&mut self) {
        if let Some(line) = self.find.current().map(|m| m.line) {
            self.reveal(line, ScrollStrategy::Center);
        }
    }

    fn reveal(&mut self, line: usize, how: ScrollStrategy) {
        if self.wrap {
            self.list.scroll_to_reveal_item(line);
        } else {
            self.scroll.scroll_to_item(line, how);
        }
    }

    fn on_key(&mut self, ev: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let k = &ev.keystroke;
        let cmd = k.modifiers.platform || k.modifiers.control;
        let in_field = self.input.read(cx).focus_handle(cx).is_focused(window);
        match k.key.as_str() {
            "f" if cmd => self.open_find(window, cx),
            "g" if cmd && k.modifiers.shift => self.find_prev(cx),
            "g" if cmd => self.find_next(cx),
            "w" if cmd => window.remove_window(),
            // Enter steps only from the find field; on a button it presses it.
            "enter" if in_field && !cmd && k.modifiers.shift => self.find_prev(cx),
            "enter" if in_field && !cmd => self.find_next(cx),
            "escape" if self.find_open => self.close_find(window, cx),
            "escape" if self.remote_ask => self.answer_remote(false, window, cx),
            "escape" => window.remove_window(),
            _ => return,
        }
        cx.stop_propagation();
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

    /// Builds every label from the state (on a state or locale change).
    fn relabel(&mut self, cx: &mut Context<Self>) {
        let l = i18n::gpui::localizer(cx);
        let s = |c: std::borrow::Cow<'_, str>| -> SharedString { c.into_owned().into() };
        let item = self.item().cloned();
        let count = self.line_count() as i64;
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
        let meta = item.as_ref().map(|it| {
            let time = self.when(it, &l, cx);
            let text = match &self.gallery.place {
                Some(p) => t!(
                    l,
                    "code-viewer-meta",
                    sender = it.sender.to_string(),
                    place = p.to_string(),
                    time = time
                ),
                None => t!(
                    l,
                    "code-viewer-meta-direct",
                    sender = it.sender.to_string(),
                    time = time
                ),
            };
            s(text)
        });
        let (find_count, find_count_label) = if self.find.query().is_empty() {
            (SharedString::default(), SharedString::default())
        } else if self.find.is_empty() {
            let none = s(t!(l, "code-viewer-find-none"));
            (none.clone(), none)
        } else {
            let index = self.find.current_index().map_or(0, |i| i + 1) as i64;
            let total = self.find.len() as i64;
            let (shown, spoken) = if self.find.capped() {
                (
                    t!(
                        l,
                        "code-viewer-find-count-capped",
                        index = index,
                        count = total
                    ),
                    t!(
                        l,
                        "code-viewer-find-count-label-capped",
                        index = index,
                        count = total
                    ),
                )
            } else {
                (
                    t!(l, "code-viewer-find-count", index = index, count = total),
                    t!(
                        l,
                        "code-viewer-find-count-label",
                        index = index,
                        count = total
                    ),
                )
            };
            (s(shown), s(spoken))
        };
        let has_doc = self.doc.is_some();
        let note = match (self.load, has_doc) {
            (Load::Loading, true) => Some(("code-viewer-loading", s(t!(l, "code-viewer-loading")))),
            (Load::Failed, true) => Some(("code-viewer-failed", s(t!(l, "code-viewer-failed")))),
            (Load::TooLarge, true) => {
                Some(("code-viewer-too-large", s(t!(l, "code-viewer-too-large"))))
            }
            (Load::NotText, true) => {
                Some(("code-viewer-not-text", s(t!(l, "code-viewer-not-text"))))
            }
            (Load::Ready, true) if self.is_html() => Some(if self.remote_ask {
                (
                    "code-viewer-remote-warning",
                    s(t!(l, "code-viewer-remote-warning")),
                )
            } else if self.view(cx) == View::Preview && self.remote == RemoteContent::Allowed {
                ("code-viewer-remote-on", s(t!(l, "code-viewer-remote-on")))
            } else if self.view(cx) == View::Preview {
                (
                    "code-viewer-preview-limits",
                    s(t!(l, "code-viewer-preview-limits")),
                )
            } else if self.preview_failed {
                (
                    "code-viewer-preview-failed",
                    s(t!(l, "code-viewer-preview-failed")),
                )
            } else if !self.has_preview(cx) {
                (
                    "code-viewer-preview-unavailable",
                    s(t!(l, "code-viewer-preview-unavailable")),
                )
            } else {
                // The reader chose the code: nothing to explain.
                ("", SharedString::default())
            })
            .filter(|(sel, _)| !sel.is_empty()),
            _ => None,
        };
        let empty = match self.load {
            Load::Loading => t!(l, "code-viewer-loading"),
            Load::TooLarge => t!(l, "code-viewer-too-large"),
            Load::NotText => t!(l, "code-viewer-not-text"),
            Load::Ready | Load::Failed => t!(l, "code-viewer-failed-empty"),
        };
        let placeholder = t!(l, "code-viewer-find-placeholder").into_owned();
        self.input.update(cx, |i, _| i.set_placeholder(placeholder));
        self.labels = Labels {
            name,
            meta,
            jump: s(t!(l, "code-viewer-jump")),
            wrap: s(t!(l, "code-viewer-wrap")),
            numbers: s(t!(l, "code-viewer-line-numbers")),
            copy: s(t!(l, "code-viewer-copy")),
            download: s(t!(l, "code-viewer-download")),
            open_editor: s(t!(l, "code-viewer-open-in-editor")),
            language: self
                .doc
                .as_ref()
                .and_then(|d| d.language())
                .map(|lang| lang.display(&l).into()),
            encoding: s(t!(l, "code-viewer-encoding")),
            line_ending: self.doc.as_ref().map(|d| match d.line_ending() {
                LineEnding::Lf => s(t!(l, "code-viewer-eol-lf")),
                LineEnding::Crlf => s(t!(l, "code-viewer-eol-crlf")),
            }),
            indent: self.doc.as_ref().and_then(|d| d.indent()).map(|i| match i {
                Indent::Spaces(n) => s(t!(l, "code-viewer-indent-spaces", count = n as i64)),
                Indent::Tabs => s(t!(l, "code-viewer-indent-tabs")),
            }),
            find_count,
            find_count_label,
            find_prev: s(t!(l, "code-viewer-find-prev")),
            find_next: s(t!(l, "code-viewer-find-next")),
            find_close: s(t!(l, "code-viewer-find-close")),
            find_region: s(t!(l, "code-viewer-find-placeholder")),
            empty: s(empty),
            note,
            editor_error: self.editor_error.map(|e| match e {
                EditorError::Copy => s(t!(l, "code-viewer-open-in-editor-failed")),
                EditorError::Command => s(t!(l, "code-viewer-open-in-editor-failed-command")),
            }),
            size: item
                .as_ref()
                .map(|it| components::files::format_size(it.file.size, &l).into()),
            lines: s(t!(l, "code-viewer-lines", count = count)),
            code_region: s(t!(l, "code-viewer-region", count = count)),
            view: s(t!(l, "code-viewer-view")),
            view_preview: s(t!(l, "code-viewer-view-preview")),
            view_code: s(t!(l, "code-viewer-view-code")),
            remote: s(t!(l, "code-viewer-remote")),
            remote_load: s(t!(l, "code-viewer-remote-load")),
            remote_load_aria: format!(
                "{}. {}",
                t!(l, "code-viewer-remote"),
                t!(l, "code-viewer-remote-warning")
            )
            .into(),
            remote_cancel: s(t!(l, "code-viewer-remote-cancel")),
        };
    }

    /// Line `ix`, from the cache or built once: its number, and its text with
    /// syntax colours and find marks (a match is drawn in `text` on the soft
    /// signal ground, which every built-in theme keeps at 4.5:1).
    fn line(&mut self, ix: usize, p: &Palette) -> Option<Rc<Line>> {
        if self.cache.palette.as_ref() != Some(p) {
            self.cache.clear();
            self.cache.palette = Some(*p);
        }
        if let Some(l) = self.cache.get(ix) {
            return Some(l);
        }
        let doc = self.doc.as_ref()?;
        let drawn = doc.drawn_line(ix);
        let (p, styles) = p;
        let known = [p[1], p[2], p[3], p[4], p[5], p[6]];
        let syntax: Vec<(Range<usize>, HighlightStyle)> = doc
            .spans(ix)
            .into_iter()
            .filter_map(|(r, c)| Some((r, c.drawn_style(styles, known, true)?)))
            .collect();
        let current = self.find.current();
        let marks: Vec<(Range<usize>, HighlightStyle)> = self
            .find
            .on_line(ix)
            .iter()
            .filter(|mk| mk.range.start < drawn.len())
            .map(|mk| {
                let is_current = current == Some(mk);
                (
                    mk.range.start..mk.range.end.min(drawn.len()),
                    HighlightStyle {
                        color: Some(p[0]),
                        background_color: Some(p[7]),
                        underline: is_current.then_some(gpui::UnderlineStyle {
                            thickness: m::SPACE_1,
                            color: Some(p[8]),
                            wavy: false,
                        }),
                        font_weight: is_current.then_some(m::font_weight_semibold()),
                        ..Default::default()
                    },
                )
            })
            .collect();
        let shown = if drawn.is_empty() { " " } else { drawn };
        let line = Rc::new(Line {
            text: shown.to_string().into(),
            styles: merge_styles(&syntax, &marks),
            number: self.gallery.line_number(ix).to_string().into(),
        });
        self.cache.insert(ix, line.clone());
        Some(line)
    }

    fn row(&mut self, ix: usize, colors: &ThemeColors, tokens: &ParlaTokens) -> Div {
        let p = palette(colors, tokens);
        let Some(line) = self.line(ix, &p) else {
            return div();
        };
        let n = ix + 1;
        let on_current = self.find.current().is_some_and(|c| c.line == ix);
        let text = StyledText::new(line.text.clone()).with_highlights(line.styles.iter().cloned());
        let line_height = m::text_row(
            m::LAYOUT_CODE_VIEWER_LINE,
            m::font_size_sm(),
            m::line_height_code(),
        );
        div()
            .debug_selector(move || format!("code-line-{n}"))
            .flex()
            .w_full()
            .when(!self.wrap, |d| d.h(line_height))
            .line_height(line_height)
            .when(on_current, |d| d.bg(colors.element_hover))
            .when(self.numbers, |d| {
                d.child(
                    div()
                        .debug_selector(move || format!("code-number-{n}"))
                        .flex_none()
                        .w(m::LAYOUT_CODE_VIEWER_GUTTER)
                        .pr(m::SPACE_5)
                        .text_right()
                        .text_color(tokens.text_subtle)
                        .child(line.number.clone()),
                )
            })
            .when(!self.numbers, |d| d.pl(m::SPACE_6))
            .child(
                div()
                    .pr(m::SPACE_6)
                    .when(self.wrap, |d| d.flex_1().min_w_0())
                    .when(!self.wrap, |d| d.flex_none().whitespace_nowrap())
                    .child(text),
            )
    }

    fn render_rows(
        &mut self,
        range: Range<usize>,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<Div> {
        let colors = *cx.theme().colors();
        let tokens = themes::parla_tokens(cx.theme());
        range.map(|ix| self.row(ix, &colors, &tokens)).collect()
    }

    fn render_wrapped(&mut self, ix: usize, _: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let colors = *cx.theme().colors();
        let tokens = themes::parla_tokens(cx.theme());
        self.row(ix, &colors, &tokens).into_any_element()
    }
}

/// What a toolbar button shows and does.
struct Tool<'a> {
    id: &'static str,
    focus: &'a FocusHandle,
    icon: Option<IconName>,
    label: SharedString,
    /// `Some` for a toggle: whether it is on.
    on: Option<bool>,
    /// Shows the icon alone; the label stays for screen readers.
    icon_only: bool,
    /// Replaces `icon` (a copy button's icon/check swap).
    glyph: Option<AnyElement>,
    /// A live region child (the copy button's "Copied" announcement).
    live: Option<Stateful<Div>>,
}

/// A toolbar button (board `.tbb`): label, optional icon, hover ground, focus
/// ring; a toggle that is on shows pressed.
fn tool_button(
    t: Tool<'_>,
    colors: &ThemeColors,
    tokens: &ParlaTokens,
    f: impl Fn(&mut Window, &mut App) + 'static,
) -> Stateful<Div> {
    let pressed = t.on == Some(true);
    let (fg, hover) = (colors.text_muted, colors.element_hover);
    let r = ring(colors);
    let id = t.id;
    let mut el = div()
        .id(id)
        .debug_selector(move || id.into())
        .track_focus(t.focus)
        .flex()
        .flex_none()
        .items_center()
        .gap(m::SPACE_3)
        .h(m::text_rows(
            m::LAYOUT_TITLEBAR_BUTTON,
            &[m::font_size_xs()],
        ))
        .px(m::SPACE_4)
        .rounded(m::radius_md())
        .text_size(m::font_size_xs())
        .font_weight(m::font_weight_medium())
        .text_color(if pressed { tokens.accent_soft_text } else { fg })
        .when(pressed, |d| d.bg(colors.accent_soft))
        .cursor_pointer()
        .focus_visible(move |s| s.shadow(r.clone()))
        .hover(move |s| s.bg(hover))
        .role(gpui::Role::Button)
        .aria_label(t.label.clone())
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation());
    if let Some(on) = t.on {
        el = el.aria_toggled(if on {
            gpui::Toggled::True
        } else {
            gpui::Toggled::False
        });
    }
    if let Some(glyph) = t.glyph {
        el = el.child(glyph);
    } else if let Some(icon) = t.icon {
        el = el.child(
            Icon::new(icon)
                .size(m::ICON_SIZE_SM)
                .color(colors.text_muted),
        );
    }
    on_activate_app(
        el.when(!t.icon_only, |d| d.child(t.label)).children(t.live),
        f,
    )
}

impl Render for CodeViewer {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.lights.follow(window);
        let colors = *cx.theme().colors();
        let tokens = themes::parla_tokens(cx.theme());
        let this = cx.entity();
        let (ui_family, ui_size) = components::live_settings::ui_font(cx);
        let lb = &self.labels;
        let can_jump = self.item().is_some_and(|it| !it.message.ts.0.is_empty());
        let has_doc = self.doc.is_some();
        let view = self.view(cx);
        // Preview and Code take the room of the file tools' words.
        let narrow = view == View::Code
            && self.has_preview(cx)
            && window.viewport_size().width < m::LAYOUT_CODE_VIEWER_NARROW;
        let left = if cfg!(target_os = "macos") {
            m::LAYOUT_TITLEBAR_LIGHTS
        } else {
            m::SPACE_6
        };

        // Header: icon, file name, sender, place and time, Jump to message.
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
            Icon::new(IconName::Code)
                .size(m::ICON_SIZE_SM)
                .color(colors.text_muted),
        )
        .child(
            div()
                .debug_selector(|| "code-viewer-name".into())
                .flex_none()
                .max_w_1_2()
                .truncate()
                .text_size(m::font_size_sm())
                .font_weight(m::font_weight_semibold())
                .child(lb.name.clone()),
        )
        .children(lb.meta.clone().map(|meta| {
            div()
                .min_w_0()
                .truncate()
                .text_size(m::font_size_xs())
                .text_color(tokens.text_subtle)
                .child(meta)
        }))
        .child(div().flex_1())
        .when(can_jump, |d| {
            let this = this.clone();
            // A bordered small button (the board's `.btn.btn-sm`), not a ghost.
            d.child(
                tool_button(
                    Tool {
                        id: "code-viewer-jump",
                        icon_only: false,
                        focus: &self.controls.jump,
                        glyph: None,
                        live: None,
                        icon: Some(IconName::Message),
                        label: lb.jump.clone(),
                        on: None,
                    },
                    &colors,
                    &tokens,
                    move |_, cx| this.update(cx, |v, cx| v.jump(cx)),
                )
                .px(m::SPACE_4)
                .rounded(m::radius_sm())
                .border(m::border_width_hairline())
                .border_color(colors.border_strong)
                .bg(colors.surface_background)
                .text_color(colors.text),
            )
        });

        // Toolbar: language (a static label), Preview or Code, Wrap, Line numbers, Copy, Download.
        let toolbar = div()
            .id("code-viewer-toolbar")
            .flex()
            .flex_none()
            .items_center()
            .gap(m::SPACE_2)
            .h(m::LAYOUT_CODE_VIEWER_TOOLBAR)
            .px(m::SPACE_5)
            .border_b(m::border_width_hairline())
            .border_color(tokens.border_subtle)
            .role(gpui::Role::Toolbar)
            .children(lb.language.clone().map(|lang| {
                div()
                    .debug_selector(|| "code-viewer-language".into())
                    .flex_none()
                    .px(m::SPACE_3)
                    .mr(m::SPACE_3)
                    .rounded(m::radius_sm())
                    .border(m::border_width_hairline())
                    .border_color(tokens.border_subtle)
                    .text_color(colors.text_muted)
                    .text_size(m::font_size_2xs())
                    .font_weight(m::font_weight_semibold())
                    .child(lang)
            }))
            .when(self.has_preview(cx), |d| {
                let choice = |id: &'static str, label: &SharedString, preview: bool| {
                    let c = &self.controls;
                    let focus = if preview {
                        &c.view_preview
                    } else {
                        &c.view_code
                    };
                    let this = this.clone();
                    let on = (view != View::Code) == preview;
                    on_activate_app(
                        segment(id, label.clone(), on, &colors)
                            .track_focus(focus)
                            .debug_selector(move || id.into()),
                        move |window, cx| {
                            this.update(cx, |v, cx| v.set_preview(preview, window, cx))
                        },
                    )
                };
                d.child(
                    segmented_group(
                        "code-viewer-view",
                        lb.view.clone(),
                        [
                            choice("code-viewer-view-preview", &lb.view_preview, true),
                            choice("code-viewer-view-code", &lb.view_code, false),
                        ],
                        &colors,
                    )
                    .mr(m::SPACE_3),
                )
            })
            // Wrap and Line numbers act on the code only.
            .when(view == View::Code, |d| {
                let this = this.clone();
                d.child(tool_button(
                    Tool {
                        id: "code-viewer-wrap",
                        icon_only: false,
                        focus: &self.controls.wrap,
                        glyph: None,
                        live: None,
                        icon: None,
                        label: lb.wrap.clone(),
                        on: Some(self.wrap),
                    },
                    &colors,
                    &tokens,
                    move |_, cx| this.update(cx, |v, cx| v.toggle_wrap(cx)),
                ))
            })
            .when(view == View::Code, |d| {
                let this = this.clone();
                d.child(tool_button(
                    Tool {
                        id: "code-viewer-numbers",
                        icon_only: false,
                        focus: &self.controls.numbers,
                        glyph: None,
                        live: None,
                        icon: None,
                        label: lb.numbers.clone(),
                        on: Some(self.numbers),
                    },
                    &colors,
                    &tokens,
                    move |_, cx| this.update(cx, |v, cx| v.toggle_numbers(cx)),
                ))
            })
            .child(div().flex_1())
            .when(has_doc, |d| {
                let this = this.clone();
                d.child(
                    tool_button(
                        Tool {
                            id: "code-viewer-copy",
                            icon_only: narrow,
                            focus: &self.controls.copy,
                            glyph: Some(components::copy_feedback::glyph(
                                &self.copy_key,
                                IconName::Copy,
                                m::ICON_SIZE_SM,
                                colors.text_muted,
                                cx.theme().status().success,
                                cx,
                            )),
                            live: components::copy_feedback::live_region(&self.copy_key, cx),
                            icon: Some(IconName::Copy),
                            label: components::copy_feedback::label(
                                &self.copy_key,
                                lb.copy.clone(),
                                cx,
                            ),
                            on: None,
                        },
                        &colors,
                        &tokens,
                        move |_, cx| this.update(cx, |v, cx| v.copy_all(cx)),
                    )
                    .when(narrow, |b| {
                        b.tooltip(components::reactions::tooltip_shared(lb.copy.clone()))
                    }),
                )
            })
            // An excerpt with no file behind it (a link preview's lines)
            // cannot be downloaded.
            .when(self.downloadable(), |d| {
                let this = this.clone();
                d.child(
                    tool_button(
                        Tool {
                            id: "code-viewer-download",
                            icon_only: narrow,
                            focus: &self.controls.download,
                            glyph: None,
                            live: None,
                            icon: Some(IconName::Download),
                            label: lb.download.clone(),
                            on: None,
                        },
                        &colors,
                        &tokens,
                        move |_, cx| this.update(cx, |v, cx| v.download(cx)),
                    )
                    .when(narrow, |b| {
                        b.tooltip(components::reactions::tooltip_shared(lb.download.clone()))
                    }),
                )
            })
            // A read-only copy in the user's editor (board: after Download).
            .when(has_doc && self.load == Load::Ready, |d| {
                let this = this.clone();
                d.child(
                    tool_button(
                        Tool {
                            id: "code-viewer-open-in-editor",
                            icon_only: narrow,
                            focus: &self.controls.editor,
                            glyph: None,
                            live: None,
                            icon: Some(IconName::External),
                            label: lb.open_editor.clone(),
                            on: None,
                        },
                        &colors,
                        &tokens,
                        move |_, cx| this.update(cx, |v, cx| v.open_in_editor(cx)),
                    )
                    // The page is a native view: it would cover the tooltip.
                    .when(self.page.is_none(), |b| {
                        b.tooltip(components::reactions::tooltip_lazy(|cx| {
                            t!(cx, "code-viewer-open-in-editor-tip").into_owned()
                        }))
                    }),
                )
            });

        // Body: the page, the lines, or why there are none.
        let count = self.line_count();
        let lines: AnyElement = if let Some(page) = self.page.clone() {
            // A tab stop that hands the keyboard to the page. The native view
            // covers what is under it, so the ring is an edge around it.
            let ring = colors.border_focused;
            div()
                .id("code-viewer-page")
                .debug_selector(|| "code-viewer-page".into())
                .track_focus(&self.controls.page)
                .role(gpui::Role::Document)
                .aria_label(lb.view_preview.clone())
                .size_full()
                .border(gpui::px(themes::ring_width()))
                .border_color(colors.surface_background)
                .focus(move |s| s.border_color(ring))
                .child(
                    gpui::canvas(
                        |_, _, _| (),
                        move |bounds, (), window, cx| page.paint(bounds, window, cx),
                    )
                    .size_full(),
                )
                .into_any_element()
        } else if has_doc && view != View::PreviewLoading {
            if self.wrap {
                list(self.list.clone(), cx.processor(Self::render_wrapped))
                    .size_full()
                    .into_any_element()
            } else {
                let longest = self.doc.as_ref().map(|d| d.longest_line());
                uniform_list("code-lines", count, cx.processor(Self::render_rows))
                    .track_scroll(&self.scroll)
                    .with_horizontal_sizing_behavior(ListHorizontalSizingBehavior::Unconstrained)
                    .with_width_from_item(longest)
                    .size_full()
                    .into_any_element()
            }
        } else {
            div()
                .debug_selector(|| "code-viewer-empty".into())
                .size_full()
                .flex()
                .items_center()
                .justify_center()
                .p(m::SPACE_8)
                .text_size(m::font_size_sm())
                .text_color(colors.text_muted)
                .font_family(ui_family.clone())
                .child(lb.empty.clone())
                .into_any_element()
        };

        let find_bar = self.find_open.then(|| {
            let step = |id: &'static str, icon: IconName, label: SharedString, next: bool| {
                let this = this.clone();
                components::controls::icon_button(id, icon, label, &colors, move |_, cx| {
                    this.update(cx, |v, cx| {
                        if next {
                            v.find_next(cx)
                        } else {
                            v.find_prev(cx)
                        }
                    })
                })
                .debug_selector(move || id.into())
            };
            let close = {
                let this = this.clone();
                components::controls::icon_button(
                    "code-viewer-find-close",
                    IconName::X,
                    lb.find_close.clone(),
                    &colors,
                    move |window, cx| this.update(cx, |v, cx| v.close_find(window, cx)),
                )
                .debug_selector(|| "code-viewer-find-close".into())
            };
            div()
                .id("code-viewer-find")
                .debug_selector(|| "code-viewer-find".into())
                .role(gpui::Role::Search)
                .aria_label(lb.find_region.clone())
                .absolute()
                .top(m::SPACE_4)
                .right(m::SPACE_7)
                .flex()
                .items_center()
                .gap(m::SPACE_3)
                .py(m::SPACE_3)
                .pl(m::SPACE_5)
                .pr(m::SPACE_3)
                .rounded(m::radius_lg())
                .border(m::border_width_hairline())
                .border_color(colors.border)
                .bg(colors.elevated_surface_background)
                .shadow(components::controls::shadow(
                    components::controls::Shadow::Lg,
                ))
                .font_family(ui_family.clone())
                .text_size(m::font_size_sm())
                .child(
                    Icon::new(IconName::Search)
                        .size(m::ICON_SIZE_SM)
                        .color(colors.text_muted),
                )
                .child(
                    div()
                        .w(m::LAYOUT_CODE_VIEWER_FIND_INPUT)
                        .px(m::SPACE_4)
                        .py(m::SPACE_2)
                        .rounded(m::radius_md())
                        .border(m::border_width_hairline())
                        .border_color(colors.border_focused)
                        .bg(colors.surface_background)
                        .font_family(self.code_font.clone())
                        .child(self.input.clone()),
                )
                .child(
                    div()
                        .id("code-viewer-find-count")
                        .debug_selector(|| "code-viewer-find-count".into())
                        .role(gpui::Role::Status)
                        .aria_label(lb.find_count_label.clone())
                        .min_w(m::LAYOUT_CODE_VIEWER_FIND_COUNT)
                        .text_size(m::font_size_xs())
                        .text_color(colors.text_muted)
                        .child(lb.find_count.clone()),
                )
                .child(step(
                    "code-viewer-find-prev",
                    IconName::ChevUp,
                    lb.find_prev.clone(),
                    false,
                ))
                .child(step(
                    "code-viewer-find-next",
                    IconName::ChevDown,
                    lb.find_next.clone(),
                    true,
                ))
                .child(close)
        });

        let body = div()
            .id("code-viewer-code")
            .debug_selector(|| "code-viewer-code".into())
            .role(gpui::Role::Region)
            .aria_label(if view == View::Code {
                lb.code_region.clone()
            } else {
                lb.view_preview.clone()
            })
            .relative()
            .flex_1()
            .min_h_0()
            .when(view == View::Code, |d| d.py(m::SPACE_4))
            .bg(colors.surface_background)
            .font_family(self.code_font.clone())
            .text_size(m::font_size_sm())
            .text_color(colors.text)
            .child(lines)
            .children(find_bar);

        // Loading the page's remote content: the offer, or the answers to the
        // question that takes the place of the note.
        let remote_tool =
            |id: &'static str,
             focus: &FocusHandle,
             label: &SharedString,
             act: fn(&mut Self, &mut Window, &mut Context<Self>)| {
                let this = this.clone();
                tool_button(
                    Tool {
                        id,
                        icon_only: false,
                        focus,
                        glyph: None,
                        live: None,
                        icon: None,
                        label: label.clone(),
                        on: None,
                    },
                    &colors,
                    &tokens,
                    move |window, cx| this.update(cx, |v, cx| act(v, window, cx)),
                )
                .h(m::ruled_rows(
                    m::SPACE_7,
                    &[m::font_size_2xs()],
                    m::border_width_hairline() * 2.0,
                ))
                .rounded(m::radius_sm())
                .border(m::border_width_hairline())
                .border_color(colors.border_strong)
                .bg(colors.surface_background)
                .text_size(m::font_size_2xs())
                .text_color(colors.text)
            };
        let c = &self.controls;
        let remote_tools: Vec<Stateful<Div>> = if self.remote_ask {
            vec![
                remote_tool(
                    "code-viewer-remote-load",
                    &c.remote_load,
                    &lb.remote_load,
                    |v, window, cx| v.answer_remote(true, window, cx),
                )
                .aria_label(lb.remote_load_aria.clone()),
                remote_tool(
                    "code-viewer-remote-cancel",
                    &c.remote_cancel,
                    &lb.remote_cancel,
                    |v, window, cx| v.answer_remote(false, window, cx),
                ),
            ]
        } else if self.offers_remote(cx) {
            vec![remote_tool(
                "code-viewer-remote",
                &c.remote,
                &lb.remote,
                Self::ask_remote,
            )]
        } else {
            Vec::new()
        };

        // Status bar: what is loading or failed, then encoding, line ends,
        // indentation, size, lines, language.
        let status =
            div()
                .debug_selector(|| "code-viewer-status".into())
                .flex()
                .flex_none()
                .items_center()
                .gap(m::SPACE_6)
                .map(|d| {
                    // The question wraps and the bar grows with it: it must
                    // be read whole.
                    if self.remote_ask {
                        d.min_h(m::LAYOUT_CODE_VIEWER_STATUS).py(m::SPACE_1)
                    } else {
                        d.h(m::ruled_rows(
                            m::LAYOUT_CODE_VIEWER_STATUS,
                            &[m::font_size_2xs()],
                            // Its own border and the remote content button's.
                            m::border_width_hairline() * 3.0,
                        ))
                    }
                })
                .px(m::SPACE_6)
                .bg(colors.background)
                .border_t(m::border_width_hairline())
                .border_color(colors.border)
                .text_size(m::font_size_2xs())
                .text_color(colors.text_muted)
                // A launch error takes the place of the standing note about the page.
                .children(
                    lb.note
                        .clone()
                        .filter(|_| view != View::Preview || lb.editor_error.is_none())
                        .map(|(sel, text)| {
                            div()
                                .id("code-viewer-note")
                                .debug_selector(move || sel.into())
                                .tooltip(components::reactions::tooltip_shared(text.clone()))
                                .role(gpui::Role::Status)
                                .aria_label(text.clone())
                                .min_w_0()
                                .map(|d| {
                                    if self.remote_ask {
                                        d.text_color(colors.text)
                                    } else {
                                        d.truncate()
                                    }
                                })
                                .child(text)
                        }),
                )
                // Not by colour alone: the words say it failed.
                .children(lb.editor_error.clone().map(|text| {
                    // Truncated in a narrow window: the tooltip has all of it.
                    div()
                        .id("code-viewer-editor-failed")
                        .tooltip(components::reactions::tooltip_shared(text.clone()))
                        .debug_selector(|| "code-viewer-editor-failed".into())
                        .role(gpui::Role::Alert)
                        .aria_label(text.clone())
                        .min_w_0()
                        .truncate()
                        .text_color(cx.theme().status().error)
                        .child(text)
                }))
                .when(!remote_tools.is_empty(), |d| {
                    d.child(
                        div()
                            .flex()
                            .flex_none()
                            .gap(m::SPACE_3)
                            .children(remote_tools),
                    )
                })
                .child(div().flex_1())
                // Never squeezed by a long notice. The question about remote
                // content has the bar to itself.
                .when(!self.remote_ask, |d| {
                    d.child(
                        div()
                            .flex()
                            .flex_none()
                            .items_center()
                            .gap(m::SPACE_6)
                            .when(has_doc, |d| {
                                d.child(
                                    div()
                                        .debug_selector(|| "code-viewer-encoding".into())
                                        .child(lb.encoding.clone()),
                                )
                            })
                            .children(lb.line_ending.clone().map(|e| {
                                div().debug_selector(|| "code-viewer-eol".into()).child(e)
                            }))
                            .children(lb.indent.clone().map(|i| {
                                div()
                                    .debug_selector(|| "code-viewer-indent".into())
                                    .child(i)
                            }))
                            .children(lb.size.clone())
                            .when(has_doc, |d| {
                                d.child(
                                    div()
                                        .debug_selector(|| "code-viewer-lines".into())
                                        .child(lb.lines.clone()),
                                )
                            })
                            .children(lb.language.clone()),
                    )
                });

        div()
            .id("code-viewer")
            .track_focus(&self.focus)
            .key_context("CodeViewer")
            .capture_key_down(cx.listener(Self::on_key))
            .flex()
            .flex_col()
            .size_full()
            .bg(colors.background)
            .text_color(colors.text)
            .font_family(ui_family)
            .text_size(ui_size)
            .child(header)
            .child(toolbar)
            .child(body)
            .child(status)
    }
}

/// The open viewer window, reused for the next file, and the workspace the
/// file belongs to.
#[derive(Default)]
struct OpenCode(
    Option<WindowHandle<CodeViewer>>,
    Option<settings::WorkspaceKey>,
);

impl Global for OpenCode {}

/// The viewer window was asked for and is still opening: another request
/// meanwhile opens no second window.
#[derive(Default)]
struct OpeningCode(
    components::open_window::Opening,
    Option<settings::WorkspaceKey>,
);

impl Global for OpeningCode {}

/// The viewer window, when one is open.
pub fn open_window(cx: &App) -> Option<WindowHandle<CodeViewer>> {
    cx.try_global::<OpenCode>().and_then(|o| o.0)
}

/// Closes the viewer (workspace switch, sign-out, workspace removal, idle lock).
pub fn close(cx: &mut App) {
    // A window still opening is not wanted either: it is removed when it appears.
    cx.default_global::<OpeningCode>().0.cancel();
    if let Some(h) = open_window(cx) {
        let _ = h.update(cx, |_, window, _| window.remove_window());
        cx.set_global(OpenCode(None, None));
    }
}

/// Closes the viewer when it shows a file of `ws` (or of an unknown
/// workspace): the main window that showed `ws` switched to another one.
pub fn close_for(ws: &settings::WorkspaceKey, cx: &mut App) {
    let opening = cx.default_global::<OpeningCode>();
    if opening.0.busy() && opening.1.as_ref().is_none_or(|k| k == ws) {
        opening.0.cancel();
    }
    let shown = cx.try_global::<OpenCode>().and_then(|o| o.1.clone());
    if shown.is_none_or(|k| &k == ws) {
        close(cx);
    }
}

/// Opens the viewer on the current file of `gallery`, or shows it in the
/// viewer already open. The whole file loads through `host`'s fetcher (the
/// workspace that owns it).
pub fn open(gallery: Gallery, host: Rc<dyn CodeHost>, cx: &mut App) {
    if gallery.is_empty() {
        return;
    }
    let fetcher = host.fetcher(cx);
    let ws = host.workspace(cx);
    if let Some(h) = open_window(cx) {
        let (g, f, ho) = (gallery.clone(), fetcher.clone(), host.clone());
        let reused = h
            .update(cx, |v, window, cx| {
                v.set_gallery(g, f, ho, window, cx);
                window.activate_window();
                v.focus(window, cx);
            })
            .is_ok();
        if reused {
            cx.set_global(OpenCode(Some(h), ws));
            return;
        }
    }
    let bounds = Bounds::centered(
        None,
        size(m::LAYOUT_WINDOW_MEDIA_WIDTH, m::LAYOUT_WINDOW_MEDIA_HEIGHT),
        cx,
    );
    if cx.default_global::<OpeningCode>().0.busy() {
        return;
    }
    let opening = cx.default_global::<OpeningCode>();
    let id = opening.0.begin();
    opening.1 = ws.clone();
    components::open_window::open_then(
        cx,
        crate::window_options::code_viewer(bounds),
        move |window, cx| {
            let v = cx.new(|cx| CodeViewer::new(gallery, fetcher, host, window, cx));
            v.update(cx, |v, cx| v.focus(window, cx));
            v
        },
        move |opened, cx| {
            if !cx.default_global::<OpeningCode>().0.finish(id) {
                // Closed while it opened.
                if let Some(h) = opened {
                    let _ = h.update(cx, |_, window, _| window.remove_window());
                }
                return;
            }
            cx.set_global(OpenCode(opened, ws));
        },
    );
}
