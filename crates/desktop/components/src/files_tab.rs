//! A Files list: a conversation's Files tab (the files shared in it) or the
//! workspace Files page's list (every file, filtered by type and person), newest first. Each row
//! has the file's type icon (or its thumbnail), name, size, sharer and date.
//! Images and PDFs open in the media viewer; other files download. Pages come
//! from the host ([`FilesSource`]); the list keeps at most
//! [`FILES_LOADED_MAX`] files and asks for the next page only when the user
//! scrolls near its end.

use std::ops::Range;
use std::sync::Arc;

use domain::{
    ConversationId, FileHit, FileKind, FileListQuery, FileRef, ImageRef, Page, WorkspaceState,
};
use gpui::{
    App, Context, Entity, FocusHandle, IntoElement, Render, SharedString, UniformListScrollHandle,
    Window, div, prelude::*, uniform_list,
};
use settings::InlineImages;
use themes::ActiveTheme;
use themes::metrics::{
    ICON_SIZE_LG, LAYOUT_MSG_AVATAR, SPACE_1, SPACE_2, SPACE_4, SPACE_5, SPACE_7, font_size_md,
    font_size_xs, font_weight_semibold, radius_md,
};

use crate::icon::{Icon, IconName};
use crate::media_viewer::{Gallery, ViewerItem, viewable};
use media::MediaImage;

/// Files asked for per page.
pub const FILES_PAGE: usize = 50;

/// Most files the tab holds; past it no further page is asked for.
pub const FILES_LOADED_MAX: usize = 500;

/// Consecutive empty pages (every file deleted or filtered out) looked past on
/// their own before the list stops and offers "Look further back".
const EMPTY_PAGES_MAX: usize = 5;

/// Rows from the end of the list at which the next page is asked for.
const PREFETCH_ROWS: usize = 8;

/// Answers a [`FilesSource::load_files`] call: a page of files, or why it
/// failed. Runs on the main thread.
pub type FilesDone = Box<dyn FnOnce(Result<Page<FileHit>, String>, &mut App)>;

/// Which files a [`FilesTab`] lists.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FilesScope {
    /// The files shared in one conversation.
    Conversation(ConversationId),
    /// Every file of the workspace, filtered by type and person.
    Workspace(FileListQuery),
}

/// What the Files tab needs from the session.
pub trait FilesSource: 'static {
    /// Members (sharer names) and the workspace's conversations.
    fn files_state(&self) -> &WorkspaceState;
    /// Loads up to `limit` files of `scope` older than `cursor` (newest first;
    /// `None` is the newest page), then calls `done`. `done` must not run
    /// inside this call.
    fn load_files(
        &mut self,
        scope: FilesScope,
        cursor: Option<Arc<str>>,
        limit: usize,
        done: FilesDone,
        cx: &mut App,
    );
    /// Opens the media viewer on `gallery`.
    fn view_file(&mut self, gallery: Gallery, cx: &mut App);
    /// Downloads `file` (or opens it, as the host does for attachments).
    fn download_file(&mut self, file: &FileRef, cx: &mut App);
    /// Opens the code viewer on the current file of `gallery`; downloads it
    /// where there is no viewer.
    fn view_code(&mut self, gallery: Gallery, cx: &mut App) {
        if let Some(it) = gallery.current() {
            let file = it.file.clone();
            self.download_file(&file, cx);
        }
    }
    /// Opens a list file in the read-only list viewer; downloads it where
    /// there is none.
    fn open_list(&mut self, file: &FileRef, cx: &mut App) {
        self.download_file(file, cx);
    }
    /// Opens a canvas file in the read-only canvas viewer; downloads it where
    /// there is none.
    fn open_canvas(&mut self, file: &FileRef, cx: &mut App) {
        self.download_file(file, cx);
    }
    /// Whether the service can forward a message: the rows then offer Forward.
    fn files_can_forward(&self) -> bool {
        false
    }
    /// The `messages.inline_images` setting: `always` shows every image's
    /// thumbnail, `on_click` only those already cached, `never` none.
    fn files_inline_images(&self, _cx: &App) -> InlineImages {
        InlineImages::OnClick
    }
}

/// Where the tab's first page is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FilesLoad {
    Loading,
    Failed,
    Ready,
}

/// The icon of a file type.
pub fn kind_icon(kind: FileKind) -> IconName {
    match kind {
        FileKind::Image => IconName::Image,
        FileKind::Video => IconName::Video,
        FileKind::Audio => IconName::Volume,
        FileKind::Snippet => IconName::Code,
        FileKind::List => IconName::Grid,
        FileKind::Pdf | FileKind::Canvas | FileKind::Other => IconName::File,
    }
}

/// What a click on hit `i` of `hits` (newest first) does: the viewer on the
/// listed images, oldest first, showing the clicked one; a PDF on its own; a
/// snippet or code file in the code viewer; a canvas in the canvas viewer;
/// a list in the list viewer;
/// anything else downloads.
pub enum FileOpen {
    View(Gallery),
    Code(Gallery),
    List(FileRef),
    Canvas(FileRef),
    Download(FileRef),
}

pub fn open_for(
    hits: &[FileHit],
    i: usize,
    sender: impl Fn(&FileHit) -> SharedString,
) -> Option<FileOpen> {
    let hit = hits.get(i)?;
    let f = &hit.file;
    if f.tombstone {
        return None;
    }
    let item = |h: &FileHit| ViewerItem {
        file: h.file.clone(),
        message: domain::MessageId {
            conversation: h
                .conversation
                .clone()
                .unwrap_or_else(|| ConversationId(Arc::from(""))),
            ts: h
                .ts
                .clone()
                .unwrap_or_else(|| domain::MessageTs(Arc::from(""))),
        },
        sender: sender(h),
        created: h.created,
    };
    if f.kind == FileKind::List {
        return Some(FileOpen::List(f.clone()));
    }
    if f.kind == FileKind::Canvas {
        return Some(FileOpen::Canvas(f.clone()));
    }
    if !viewable(f) {
        if crate::code_viewer::is_code(f) {
            return Some(FileOpen::Code(Gallery::new(vec![item(hit)], 0)));
        }
        return Some(FileOpen::Download(f.clone()));
    }
    if f.kind == FileKind::Pdf {
        return Some(FileOpen::View(Gallery::new(vec![item(hit)], 0)));
    }
    let mut items = Vec::new();
    let mut at = 0;
    for (n, h) in hits.iter().enumerate().rev() {
        if h.file.kind != FileKind::Image || !viewable(&h.file) {
            continue;
        }
        if n == i {
            at = items.len();
        }
        items.push(item(h));
    }
    Some(FileOpen::View(Gallery::new(items, at)))
}

/// What the tab asks of its host.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FilesTabEvent {
    /// The row's Forward: the host opens the forward dialog for this message.
    ForwardRequested {
        id: domain::MessageId,
        /// The file's name, for a message the host has not loaded.
        file: SharedString,
    },
}

impl<S: FilesSource> gpui::EventEmitter<FilesTabEvent> for FilesTab<S> {}

pub struct FilesTab<S: FilesSource> {
    session: Entity<S>,
    scope: FilesScope,
    hits: Vec<FileHit>,
    next: Option<Arc<str>>,
    load: FilesLoad,
    /// A next page is in flight.
    loading_more: bool,
    /// The last next page failed: nothing more is asked for until the user
    /// picks Retry at the end of the list (or the tab reloads).
    more_failed: bool,
    /// Empty pages in a row looked past on their own (see [`EMPTY_PAGES_MAX`]).
    empty_run: usize,
    /// Each row's line under the name (size, sharer, date), built once when
    /// its page arrives, parallel to `hits`.
    metas: Vec<SharedString>,
    /// Bumped on each reload so an answer for an older load is dropped.
    generation: u64,
    cursor: usize,
    focus: FocusHandle,
    scroll: UniformListScrollHandle,
    /// Whether each listed image's thumbnail is in the disk cache, checked
    /// once per file (at most [`FILES_LOADED_MAX`] entries; cleared on reload).
    /// Viewing an image does not change it: the viewer fetches the original
    /// or the largest rendition, never this preview, and the tab is built
    /// anew on each visit, so a preview the timeline cached meanwhile shows
    /// next time.
    cached_thumbs: std::collections::HashMap<domain::FileId, bool>,
}

impl<S: FilesSource> FilesTab<S> {
    pub fn new(session: Entity<S>, scope: FilesScope, cx: &mut Context<Self>) -> Self {
        let mut this = Self {
            session,
            scope,
            hits: Vec::new(),
            next: None,
            load: FilesLoad::Loading,
            loading_more: false,
            more_failed: false,
            empty_run: 0,
            metas: Vec::new(),
            generation: 0,
            cursor: 0,
            focus: cx.focus_handle().tab_stop(true),
            scroll: UniformListScrollHandle::new(),
            cached_thumbs: std::collections::HashMap::new(),
        };
        this.reload(cx);
        this
    }

    pub fn scope(&self) -> &FilesScope {
        &self.scope
    }

    /// Lists another scope: starts over from its newest page. The same scope
    /// is a no-op.
    pub fn set_scope(&mut self, scope: FilesScope, cx: &mut Context<Self>) {
        if self.scope == scope {
            return;
        }
        self.scope = scope;
        self.hits.clear();
        self.metas.clear();
        self.next = None;
        self.cursor = 0;
        // The new list starts at its top.
        self.scroll = UniformListScrollHandle::new();
        self.reload(cx);
    }

    /// Whether the list is scrolled to its end (a test hook; the uniform
    /// list does not report its top row once scrolled).
    pub fn scrolled_to_end(&self) -> bool {
        self.scroll.is_scrolled_to_end() == Some(true)
    }

    pub fn load(&self) -> FilesLoad {
        self.load
    }

    /// The row the keyboard is on.
    pub fn cursor(&self) -> usize {
        self.cursor
    }

    /// The list's focus (arrow keys move, Enter opens).
    pub fn focus_handle(&self) -> FocusHandle {
        self.focus.clone()
    }

    /// Names of the listed files, in order (a test hook).
    pub fn file_names(&self) -> Vec<String> {
        self.hits.iter().map(|h| display_name(&h.file)).collect()
    }

    /// An older page may still be asked for.
    pub fn has_more(&self) -> bool {
        self.next.is_some() && self.hits.len() < FILES_LOADED_MAX
    }

    /// Starts over from the newest page (on open, Retry, or a new visit).
    pub fn reload(&mut self, cx: &mut Context<Self>) {
        self.generation += 1;
        self.cached_thumbs.clear();
        self.load = FilesLoad::Loading;
        self.loading_more = false;
        self.more_failed = false;
        self.empty_run = 0;
        self.request(None, cx);
        cx.notify();
    }

    /// Asks for the next older page, once at a time, while under the cap and
    /// unless the last one failed (see [`Self::retry_more`]).
    pub fn load_more(&mut self, cx: &mut Context<Self>) {
        if self.load != FilesLoad::Ready
            || self.loading_more
            || self.more_failed
            || !self.has_more()
        {
            return;
        }
        self.loading_more = true;
        let cursor = self.next.clone();
        self.request(cursor, cx);
        // The footer shows the loading row (a retained view repaints only when notified).
        cx.notify();
    }

    /// The user asked to look further back after empty pages stopped the
    /// automatic advance.
    pub fn look_further_back(&mut self, cx: &mut Context<Self>) {
        self.empty_run = 0;
        self.load_more(cx);
        cx.notify();
    }

    /// The user asked again for the next page after it failed.
    pub fn retry_more(&mut self, cx: &mut Context<Self>) {
        self.more_failed = false;
        self.load_more(cx);
        cx.notify();
    }

    /// Scrolls to the end of the list (a test hook).
    pub fn scroll_to_end(&mut self) {
        let n = self.row_count();
        self.scroll
            .scroll_to_item(n.saturating_sub(1), gpui::ScrollStrategy::Bottom);
    }

    /// The empty state's title and hint: the conversation's, the workspace's
    /// own (no filter set: nothing shared yet), or the filter's (a test hook).
    pub fn empty_copy(&self, cx: &App) -> (String, String) {
        let l = i18n::gpui::localizer(cx);
        match &self.scope {
            FilesScope::Conversation(_) => (
                t!(l, "files-empty-title").into_owned(),
                t!(l, "files-empty-hint").into_owned(),
            ),
            FilesScope::Workspace(q) if *q == FileListQuery::default() => (
                t!(l, "files-workspace-none-title").into_owned(),
                t!(l, "files-workspace-none-hint").into_owned(),
            ),
            FilesScope::Workspace(_) => (
                t!(l, "files-workspace-empty-title").into_owned(),
                t!(l, "files-workspace-empty-hint").into_owned(),
            ),
        }
    }

    /// What the row after the files shows, if anything.
    fn footer(&self) -> Option<Footer> {
        if self.loading_more {
            Some(Footer::Loading)
        } else if self.more_failed {
            Some(Footer::Failed)
        } else if self.next.is_some() && self.hits.len() >= FILES_LOADED_MAX {
            Some(Footer::Cap)
        } else {
            None
        }
    }

    fn row_count(&self) -> usize {
        self.hits.len() + usize::from(self.footer().is_some())
    }

    fn request(&mut self, cursor: Option<Arc<str>>, cx: &mut Context<Self>) {
        let generation = self.generation;
        let more = cursor.is_some();
        let this = cx.weak_entity();
        // The host may answer while it is itself being updated; the tab reads
        // it when the page lands, so take the answer on the next cycle.
        let done: FilesDone = Box::new(move |r, cx| {
            cx.defer(move |cx| {
                this.update(cx, |t, cx| t.answered(generation, more, r, cx))
                    .ok();
            });
        });
        let scope = self.scope.clone();
        // Always a whole page: the provider's cursor is a page number, so a
        // smaller limit would shift the next offset (the list takes only what
        // fits under the cap).
        self.session.update(cx, |s, cx| {
            s.load_files(scope, cursor, FILES_PAGE, done, cx)
        });
    }

    fn answered(
        &mut self,
        generation: u64,
        more: bool,
        r: Result<Page<FileHit>, String>,
        cx: &mut Context<Self>,
    ) {
        if generation != self.generation {
            return;
        }
        match (r, more) {
            (Ok(page), false) => {
                self.hits = page.items;
                self.hits.truncate(FILES_LOADED_MAX);
                self.next = page.next;
                self.load = FilesLoad::Ready;
                self.cursor = self.cursor.min(self.hits.len().saturating_sub(1));
                self.metas.clear();
            }
            (Ok(page), true) => {
                self.loading_more = false;
                let room = FILES_LOADED_MAX.saturating_sub(self.hits.len());
                self.hits.extend(page.items.into_iter().take(room));
                self.next = page.next;
            }
            (Err(_), false) => self.load = FilesLoad::Failed,
            (Err(_), true) => {
                self.loading_more = false;
                self.more_failed = true;
                if self.hits.is_empty() {
                    // Nothing listed to keep: show the error and its Retry.
                    self.load = FilesLoad::Failed;
                }
                cx.notify();
                return;
            }
        }
        self.build_metas(cx);
        if self.load == FilesLoad::Ready
            && self.hits.is_empty()
            && self.has_more()
            && self.empty_run < EMPTY_PAGES_MAX
        {
            // A page of deleted files only: look further back, a few pages at
            // most, then wait for the user.
            self.empty_run += 1;
            self.load_more(cx);
        }
        cx.notify();
    }

    /// Builds the line under each row that has none yet (the new page's).
    fn build_metas(&mut self, cx: &App) {
        let l = i18n::Translate::localizer(cx);
        let tz = crate::time_zone(cx);
        let state = self.session.read(cx).files_state();
        for h in &self.hits[self.metas.len()..] {
            let sharer = crate::message_row::author_name(
                h.author.as_ref().and_then(|u| state.members.get(u)),
                l,
            );
            let date =
                h.ts.as_ref()
                    .and_then(|t| t.0.split('.').next()?.parse::<i64>().ok())
                    .and_then(|s| jiff::Timestamp::from_second(s).ok())
                    .or(h.created)
                    .map(|t| l.date(t, &tz))
                    .unwrap_or_default();
            self.metas.push(
                t!(
                    l,
                    "files-row-meta",
                    size = crate::files::format_size(h.file.size, l),
                    sharer = sharer.to_string(),
                    date = date
                )
                .into_owned()
                .into(),
            );
        }
    }

    /// Opens row `i`: the viewer for images and PDFs, the code viewer for code,
    /// else a download.
    pub fn open(&mut self, i: usize, cx: &mut Context<Self>) {
        let app: &App = cx;
        let l = i18n::Translate::localizer(app);
        let state = self.session.read(app).files_state();
        let open = open_for(&self.hits, i, |h| {
            crate::message_row::author_name(h.author.as_ref().and_then(|u| state.members.get(u)), l)
        });
        self.cursor = i.min(self.hits.len().saturating_sub(1));
        match open {
            Some(FileOpen::View(g)) => self.session.update(cx, |s, cx| s.view_file(g, cx)),
            Some(FileOpen::Code(g)) => self.session.update(cx, |s, cx| s.view_code(g, cx)),
            Some(FileOpen::List(f)) => self.session.update(cx, |s, cx| s.open_list(&f, cx)),
            Some(FileOpen::Canvas(f)) => self.session.update(cx, |s, cx| s.open_canvas(&f, cx)),
            Some(FileOpen::Download(f)) => self.session.update(cx, |s, cx| s.download_file(&f, cx)),
            None => {}
        }
        cx.notify();
    }

    /// The line under row `i`'s name: size, sharer and date.
    pub fn row_meta(&self, i: usize) -> Option<String> {
        self.metas.get(i).map(|m| m.to_string())
    }

    /// The thumbnail row `f` shows: the preview the timeline shows (so a
    /// cached one is reused), when the setting allows it.
    fn thumbnail(
        &mut self,
        f: &FileRef,
        inline: InlineImages,
        window: gpui::WindowId,
        cx: &App,
    ) -> Option<ImageRef> {
        if f.kind != FileKind::Image || f.tombstone {
            return None;
        }
        let src = ImageRef::Provider(f.best_thumb(crate::files::preview_w())?.url.clone());
        let show = match inline {
            InlineImages::Always => true,
            InlineImages::Never => false,
            InlineImages::OnClick => *self.cached_thumbs.entry(f.id.clone()).or_insert_with(|| {
                media::image_cache(Some(window), cx).is_some_and(|c| c.on_disk(&src))
            }),
        };
        show.then_some(src)
    }

    fn on_key(&mut self, ev: &gpui::KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        let k = &ev.keystroke;
        if k.modifiers.platform || k.modifiers.control || k.modifiers.alt || self.hits.is_empty() {
            return;
        }
        let last = self.hits.len() - 1;
        let at = self.cursor.min(last);
        let next = match k.key.as_str() {
            "up" => at.saturating_sub(1),
            "down" => (at + 1).min(last),
            "home" => 0,
            "end" => last,
            "enter" | "space" => {
                cx.stop_propagation();
                if !k.modifiers.shift && !ev.is_held {
                    self.open(at, cx);
                }
                return;
            }
            _ => return,
        };
        cx.stop_propagation();
        self.cursor = next;
        self.scroll
            .scroll_to_item(next, gpui::ScrollStrategy::Nearest);
        if next + PREFETCH_ROWS >= self.hits.len() {
            self.load_more(cx);
        }
        cx.notify();
    }

    fn render_rows(
        &mut self,
        range: Range<usize>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<gpui::AnyElement> {
        if range.end + PREFETCH_ROWS >= self.hits.len() {
            // A no-op while a page is in flight or after one failed.
            self.load_more(cx);
        }
        let theme = cx.theme().clone();
        let colors = *theme.colors();
        let tokens = themes::parla_tokens(&theme);
        let ring_at = self.focus.is_focused(window).then_some(self.cursor);
        let inline = self.session.read(cx).files_inline_images(cx);
        let can_forward = self.session.read(cx).files_can_forward();
        let me = cx.entity();
        let tile = LAYOUT_MSG_AVATAR;
        let mut out = Vec::with_capacity(range.len());
        for i in range {
            let Some(f) = self.hits.get(i).map(|h| h.file.clone()) else {
                if let Some(footer) = self.footer() {
                    out.push(self.render_footer(footer, &colors, cx));
                }
                break;
            };
            let f = &f;
            let gone = f.tombstone;
            // A deleted file's row is dimmed. Dim its colours, not the row:
            // GPUI Fast multiplies element opacity into every paint, so the
            // thumbnail tile's border (a one-pixel edge over its fill) drew as
            // a darker outline over the faded fill. `faded` composites each
            // colour over the list first, as main's group opacity drew them.
            let ground = colors.editor_background;
            let fade = |colour: gpui::Hsla| {
                if gone {
                    themes::color::faded(colour, ground, colors.opacity.disabled.unwrap_or(0.5))
                } else {
                    colour
                }
            };
            let name = display_name(f);
            let meta = self.metas.get(i).cloned().unwrap_or_default();
            let thumb = self.thumbnail(f, inline, window.window_handle().window_id(), cx);
            let lead = match thumb {
                Some(src) => {
                    let key = format!("files-thumb-{i}");
                    div()
                        .debug_selector(move || key)
                        .when(gone, |d| d.opacity(colors.opacity.disabled.unwrap_or(0.5)))
                        .child(
                            MediaImage::new(src, name.clone())
                                .max_size(tile.as_f32(), tile.as_f32())
                                .fixed(),
                        )
                        .into_any_element()
                }
                None => Icon::new(kind_icon(f.kind))
                    .size(ICON_SIZE_LG)
                    .color(fade(colors.text_muted))
                    .into_any_element(),
            };
            let id = format!("files-row-{i}");
            let sel = id.clone();
            let hover = colors.element_hover;
            let ring_colors = themes::ThemeColors {
                border_focused: fade(colors.border_focused),
                ..colors
            };
            out.push(
                div()
                    .id(SharedString::from(id))
                    .debug_selector(move || sel.clone())
                    .flex()
                    .items_center()
                    .gap(SPACE_5)
                    .w_full()
                    .px(SPACE_7)
                    .py(SPACE_4)
                    .when(!gone, |d| d.cursor_pointer().hover(move |d| d.bg(hover)))
                    .when(ring_at == Some(i), |d| {
                        d.bg(fade(colors.element_selected))
                            .shadow(crate::controls::ring(&ring_colors))
                    })
                    .on_click(cx.listener(move |this, _, window, cx| {
                        // The list takes the focus so the clicked row shows
                        // as the selected one and the arrows go on from it.
                        window.focus(&this.focus, cx);
                        this.open(i, cx)
                    }))
                    .child(
                        div()
                            .flex()
                            .flex_none()
                            .items_center()
                            .justify_center()
                            .size(tile)
                            .rounded(radius_md())
                            .overflow_hidden()
                            .bg(fade(tokens.bg_sunken))
                            .border(themes::metrics::border_width_hairline())
                            .border_color(fade(tokens.border_subtle))
                            .child(lead),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .flex_1()
                            .min_w_0()
                            .gap(SPACE_1)
                            .child(
                                div()
                                    .overflow_hidden()
                                    .whitespace_nowrap()
                                    .text_ellipsis()
                                    .text_size(font_size_md())
                                    .font_weight(font_weight_semibold())
                                    .text_color(fade(colors.text))
                                    .child(name),
                            )
                            .child(
                                div()
                                    .overflow_hidden()
                                    .whitespace_nowrap()
                                    .text_ellipsis()
                                    .text_size(font_size_xs())
                                    .text_color(fade(tokens.text_subtle))
                                    .child(meta),
                            ),
                    )
                    .children(
                        forward_target(&self.hits[i], can_forward && !gone).map(|id| {
                            let me = me.clone();
                            let label = display_name(f);
                            let file_name = SharedString::from(label.clone());
                            let name = t!(cx, "forward-file-action", name = label);
                            crate::controls::icon_button_sized(
                                SharedString::from(format!("files-forward-{i}")),
                                IconName::Forward,
                                name.into_owned(),
                                crate::controls::IconButtonSize::Large,
                                &colors,
                                move |_, cx| {
                                    me.update(cx, |_, cx| {
                                        cx.emit(FilesTabEvent::ForwardRequested {
                                            id: id.clone(),
                                            file: file_name.clone(),
                                        })
                                    })
                                },
                            )
                            .debug_selector(move || format!("files-forward-{i}"))
                            // The row's own click opens the file.
                            .on_click(|_, _, cx| cx.stop_propagation())
                        }),
                    )
                    .into_any_element(),
            );
        }
        out
    }

    /// The row after the files: the next page loading, its failure with
    /// Retry, or the hint that the list stops at [`FILES_LOADED_MAX`].
    fn render_footer(
        &self,
        footer: Footer,
        colors: &themes::ThemeColors,
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        let row = div()
            .flex()
            .items_center()
            .justify_center()
            .gap(SPACE_4)
            .w_full()
            .h(LAYOUT_MSG_AVATAR + SPACE_4 + SPACE_4)
            .px(SPACE_7)
            .text_size(font_size_xs())
            .text_color(colors.text_muted);
        match footer {
            Footer::Loading => row
                .debug_selector(|| "files-more-loading".into())
                .child(
                    Icon::new(IconName::Refresh)
                        .size(ICON_SIZE_LG)
                        .color(colors.text_muted),
                )
                .child(t!(cx, "files-loading-more").into_owned())
                .into_any_element(),
            Footer::Failed => row
                .debug_selector(|| "files-more-failed".into())
                .child(t!(cx, "files-load-more-error").into_owned())
                .child(crate::controls::on_activate(
                    crate::controls::compact(crate::controls::button(
                        "files-more-retry",
                        t!(cx, "load-retry").into_owned(),
                        crate::controls::ButtonKind::Secondary,
                        true,
                        colors,
                    ))
                    .debug_selector(|| "files-more-retry".into()),
                    cx,
                    |this: &mut Self, _, cx| this.retry_more(cx),
                ))
                .into_any_element(),
            Footer::Cap => row
                .debug_selector(|| "files-end".into())
                .child(t!(cx, "files-end-cap", count = FILES_LOADED_MAX).into_owned())
                .into_any_element(),
        }
    }
}

/// What the row after the files shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Footer {
    Loading,
    Failed,
    Cap,
}

fn display_name(f: &FileRef) -> String {
    f.title
        .as_deref()
        .filter(|t| !t.is_empty())
        .unwrap_or(&f.name)
        .to_string()
}

impl<S: FilesSource> gpui::Focusable for FilesTab<S> {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

/// The message a row's Forward sends: where the file was shared, when known.
fn forward_target(hit: &FileHit, on: bool) -> Option<domain::MessageId> {
    if !on {
        return None;
    }
    Some(domain::MessageId {
        conversation: hit.conversation.clone()?,
        ts: hit.ts.clone()?,
    })
}

impl<S: FilesSource> Render for FilesTab<S> {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let colors = *theme.colors();
        let root = div()
            .id("files-tab")
            .debug_selector(|| "files-tab".into())
            .flex()
            .flex_col()
            .size_full()
            .bg(colors.editor_background);
        match self.load {
            FilesLoad::Loading => root.child(crate::load_state::skeleton(
                "files-loading",
                3,
                t!(cx, "files-loading").into_owned(),
                cx,
            )),
            FilesLoad::Failed => root.child(crate::load_state::load_error(
                "files-error",
                "files-retry",
                t!(cx, "files-load-error-title").into_owned(),
                t!(cx, "files-load-error-hint").into_owned(),
                t!(cx, "load-retry").into_owned(),
                cx,
                |this: &mut Self, _, cx| this.reload(cx),
            )),
            FilesLoad::Ready if self.hits.is_empty() && self.loading_more => root.child(
                div()
                    .flex()
                    .flex_1()
                    .items_center()
                    .justify_center()
                    .child(self.render_footer(Footer::Loading, &colors, cx)),
            ),
            FilesLoad::Ready if self.hits.is_empty() => {
                let (title, hint) = self.empty_copy(cx);
                let older = self.has_more().then(|| {
                    crate::controls::on_activate(
                        crate::controls::compact(crate::controls::button(
                            "files-look-back",
                            t!(cx, "files-load-older").into_owned(),
                            crate::controls::ButtonKind::Secondary,
                            true,
                            &colors,
                        ))
                        .debug_selector(|| "files-look-back".into()),
                        cx,
                        |this: &mut Self, _, cx| this.look_further_back(cx),
                    )
                });
                root.child(
                    div()
                        .debug_selector(|| "files-empty".into())
                        .flex()
                        .flex_col()
                        .flex_1()
                        .items_center()
                        .justify_center()
                        .gap(SPACE_2)
                        .child(
                            Icon::new(IconName::Layers)
                                .size(ICON_SIZE_LG)
                                .color(colors.text_muted),
                        )
                        .child(crate::controls::empty_state(title, hint, &colors).py_0())
                        .children(older),
                )
            }
            FilesLoad::Ready => root.child(
                div()
                    .id("files-list")
                    .track_focus(&self.focus)
                    .on_key_down(cx.listener(Self::on_key))
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_h_0()
                    .py(SPACE_2)
                    .child(
                        uniform_list(
                            "files-rows",
                            self.row_count(),
                            cx.processor(Self::render_rows),
                        )
                        .track_scroll(&self.scroll)
                        .w_full()
                        .flex_1()
                        .min_h_0(),
                    ),
            ),
        }
    }
}
