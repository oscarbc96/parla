//! A multi-line text input for the composer: IME composition (marked text), selection by
//! keyboard and mouse, word moves, clipboard, undo and redo, soft wrap. Written against
//! GPUI's `EntityInputHandler`; the layout (carets, rows, hit testing) comes from GPUI's
//! text system, the text model lives in [`Buffer`].

mod buffer;
mod caret_view;
mod code_label;
mod element;
mod history;
mod scroll;

use std::ops::Range;
use std::rc::Rc;

use gpui::{
    App, Bounds, ClipboardItem, Context, Entity, EntityInputHandler, EventEmitter, FocusHandle,
    Focusable, IntoElement, KeyBinding, Pixels, Point, Render, SharedString, UTF16Selection,
    Window, actions, div, prelude::*, px,
};
use gpui_base::{Scrollbar, ScrollbarMode};
use themes::ActiveTheme;

use crate::keys::binding;
use crate::live_format::{self, StyleKind, StyleSet, Styles};
use crate::{Motion, motion};

use buffer::utf16_to_utf8_offset;
pub use buffer::{Buffer, Selection};
use caret_view::Caret;
pub(crate) use element::selection_background;
use element::{Laid, TextElement};
use history::{History, Snapshot};
use scroll::InputScroll;

actions!(
    text_input,
    [
        Left,
        Right,
        Up,
        Down,
        WordLeft,
        WordRight,
        LineStart,
        LineEnd,
        DocStart,
        DocEnd,
        SelectLeft,
        SelectRight,
        SelectUp,
        SelectDown,
        SelectWordLeft,
        SelectWordRight,
        SelectLineStart,
        SelectLineEnd,
        SelectDocStart,
        SelectDocEnd,
        SelectAll,
        Backspace,
        Delete,
        DeleteWordLeft,
        DeleteWordRight,
        DeleteToLineStart,
        DeleteToLineEnd,
        Cut,
        Copy,
        Paste,
        Undo,
        Redo
    ]
);

/// Key context of the input (the composer embeds one).
pub const KEY_CONTEXT: &str = "TextInput";

/// Keys the focused code language list takes for itself, so no binding of the
/// draft's runs for them.
pub(crate) fn bind_focus_keys(cx: &mut App) {
    cx.bind_keys(
        [
            "up",
            "down",
            "tab",
            "shift-tab",
            "escape",
            "shift-enter",
            "backspace",
            "cmd-backspace",
            "alt-backspace",
            "ctrl-backspace",
            "ctrl-shift-backspace",
        ]
        .map(|k| KeyBinding::new(k, gpui::NoAction, Some(code_label::KEY_CONTEXT))),
    );
}

/// Registers the default key bindings (the app loads the same ones from its keymap files).
pub fn init(cx: &mut App) {
    bind_focus_keys(cx);
    let c = Some(KEY_CONTEXT);
    let mut keys = vec![
        KeyBinding::new("left", Left, c),
        KeyBinding::new("right", Right, c),
        KeyBinding::new("down", Down, c),
        KeyBinding::new("shift-left", SelectLeft, c),
        KeyBinding::new("shift-right", SelectRight, c),
        KeyBinding::new("shift-up", SelectUp, c),
        KeyBinding::new("shift-down", SelectDown, c),
        KeyBinding::new("backspace", Backspace, c),
        KeyBinding::new("delete", Delete, c),
        KeyBinding::new("shift-backspace", Backspace, c),
    ];
    let mac = cfg!(target_os = "macos");
    // macOS and the other platforms differ only in the modifier names.
    for (word, line, doc, cmd) in [
        ("alt", "cmd", "cmd", "cmd"),
        ("ctrl", "none", "ctrl", "ctrl"),
    ] {
        keys.extend([
            binding(&format!("{word}-left"), WordLeft, c, cx),
            binding(&format!("{word}-right"), WordRight, c, cx),
            binding(&format!("{word}-shift-left"), SelectWordLeft, c, cx),
            binding(&format!("{word}-shift-right"), SelectWordRight, c, cx),
            binding(&format!("{word}-backspace"), DeleteWordLeft, c, cx),
            binding(&format!("{cmd}-x"), Cut, c, cx),
            binding(&format!("{cmd}-c"), Copy, c, cx),
            binding(&format!("{cmd}-z"), Undo, c, cx),
        ]);
        // On macOS ctrl-a is the Cocoa "start of line" key, not Select All.
        if !(mac && cmd == "ctrl") {
            keys.push(binding(&format!("{cmd}-a"), SelectAll, c, cx));
        }
        if line != "none" {
            keys.extend([
                binding(&format!("{line}-left"), LineStart, c, cx),
                binding(&format!("{line}-right"), LineEnd, c, cx),
                binding(&format!("{line}-shift-left"), SelectLineStart, c, cx),
                binding(&format!("{line}-shift-right"), SelectLineEnd, c, cx),
            ]);
        }
        keys.extend([
            binding(&format!("{doc}-up"), DocStart, c, cx),
            binding(&format!("{doc}-down"), DocEnd, c, cx),
            binding(&format!("{doc}-shift-up"), SelectDocStart, c, cx),
            binding(&format!("{doc}-shift-down"), SelectDocEnd, c, cx),
        ]);
    }
    keys.extend([
        KeyBinding::new("cmd-shift-z", Redo, c),
        KeyBinding::new("ctrl-shift-z", Redo, c),
        KeyBinding::new("ctrl-y", Redo, c),
        KeyBinding::new("home", LineStart, c),
        KeyBinding::new("end", LineEnd, c),
        KeyBinding::new("shift-home", SelectLineStart, c),
        KeyBinding::new("shift-end", SelectLineEnd, c),
    ]);
    if mac {
        // The standard Cocoa emacs-style editing keys.
        keys.extend([
            KeyBinding::new("ctrl-a", LineStart, c),
            KeyBinding::new("ctrl-e", LineEnd, c),
            KeyBinding::new("ctrl-f", Right, c),
            KeyBinding::new("ctrl-b", Left, c),
            KeyBinding::new("ctrl-n", Down, c),
            KeyBinding::new("ctrl-p", Up, c),
            KeyBinding::new("ctrl-d", Delete, c),
            KeyBinding::new("ctrl-h", Backspace, c),
            KeyBinding::new("ctrl-backspace", DeleteWordLeft, c),
            KeyBinding::new("ctrl-alt-backspace", DeleteWordLeft, c),
            KeyBinding::new("cmd-backspace", DeleteToLineStart, c),
            KeyBinding::new("ctrl-shift-a", SelectLineStart, c),
            KeyBinding::new("ctrl-shift-e", SelectLineEnd, c),
            KeyBinding::new("alt-delete", DeleteWordRight, c),
            KeyBinding::new("cmd-delete", DeleteToLineEnd, c),
            KeyBinding::new("ctrl-k", DeleteToLineEnd, c),
            KeyBinding::new("cmd-v", Paste, c),
        ]);
    } else {
        keys.extend([
            KeyBinding::new("ctrl-delete", DeleteWordRight, c),
            KeyBinding::new("shift-delete", Cut, c),
            KeyBinding::new("ctrl-insert", Copy, c),
            KeyBinding::new("shift-insert", Paste, c),
            KeyBinding::new("ctrl-shift-backspace", DeleteToLineStart, c),
            KeyBinding::new("ctrl-shift-delete", DeleteToLineEnd, c),
            KeyBinding::new("ctrl-v", Paste, c),
        ]);
    }
    cx.bind_keys(keys);
}

/// Emitted whenever the text changes (not for caret moves).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TextInputEvent {
    Changed,
}

/// Whether pasting text over a selection of a field needs a space after it.
pub(crate) type PasteJoins = fn(&str, Range<usize>, &str) -> bool;

/// Rows kept visible before the input scrolls.
const MAX_ROWS: f32 = 10.0;

/// Resolves the image to draw in place of a span's text (a custom emoji).
pub type SpanImages = Rc<dyn Fn(&domain::Inline, &App) -> Option<domain::ImageRef>>;

/// Copy of a field whose host holds more than the text shows (the search
/// pills): `whole` goes to the clipboard in place of the selection.
pub(crate) fn copy_in_place_of_selection(whole: String, cx: &mut App) {
    cx.write_to_clipboard(ClipboardItem::new_string(whole));
}

pub struct TextInput {
    buf: Buffer,
    history: History,
    focus: FocusHandle,
    placeholder: SharedString,
    /// The placeholder's colour; `None` is the theme's muted text.
    placeholder_color: Option<gpui::Hsla>,
    /// The last painted layout, for hit testing and vertical moves.
    laid: Option<Laid>,
    /// Horizontal target kept across consecutive Up/Down moves.
    vertical_x: Option<Pixels>,
    /// The byte where End left the caret at the end of a soft-wrapped row: it
    /// is the same offset as the start of the next row, so the caret keeps
    /// its row only while the head is still there.
    upstream_at: Option<usize>,
    scroll: InputScroll,
    /// The caret state the scroll last followed; the wheel and the scrollbar
    /// move the text freely until it changes.
    followed: Option<Followed>,
    selecting: bool,
    /// Where a selection drag is held, above or below a scrollable box.
    drag: Option<Point<Pixels>>,
    /// The host shows a popup that owns Down: the input leaves that key to it.
    intercept_down: bool,
    /// The next paste gets a space after it (a search filter before a word).
    pub(crate) space_after_paste: bool,
    /// Set by a host that treats a paste specially: whether pasting over a
    /// selection of the text needs a space after it. For platform pastes (the
    /// browser app's paste event), which reach no [`Paste`] action it can see.
    pub(crate) paste_joins: Option<PasteJoins>,
    /// A platform paste changed the text; the host takes it.
    pub(crate) pasted: bool,
    /// Shown as bullets; copy, cut and IME reads of the value are refused.
    masked: bool,
    /// One line: newlines in pasted or committed text become spaces.
    single_line: bool,
    /// Accessible name, for a field whose label sits beside it.
    aria_label: Option<gpui::SharedString>,
    /// The last text change came from the user (typing, paste, delete, undo),
    /// not from a program setting the text.
    user_edit: bool,
    /// The range the platform typed into the input on the last change, if it
    /// was typing (not paste, an insert or a program setting the text).
    last_typed: Option<Range<usize>>,
    /// Draws an image in place of a span's text (custom emoji), when it
    /// returns one and the image cache is loaded.
    span_images: Option<SpanImages>,
    /// A span drawn as a token (a typed slash command), when the host marks one.
    token: Option<InputToken>,
    /// The caret, a view of its own so a blink repaints only it.
    caret: Entity<Caret>,
    /// Where the text element hands the caret its bounds.
    caret_slot: caret_view::Slot,
    /// Bumped on every text change; with the selection and composition it
    /// tells `render` that the user acted, so the caret restarts solid.
    rev: u64,
    /// The code block (by its start) whose language list is open.
    code_menu: Option<usize>,
    /// The press that closed that list from outside, so its label stays closed.
    code_menu_closed: crate::menu_toggle::JustClosed<usize>,
    /// The open list's focus and scroll. Kept until the next draw, which gives
    /// the draft back a focus left on a closed list.
    code_menu_focus: Option<code_label::ListFocus>,
    seen: Option<(Selection, Option<Range<usize>>, u64)>,
    caret_subs: Vec<gpui::Subscription>,
    renders: usize,
    /// How often laying the text out changed the input, see the text element.
    layout_writes: usize,
    /// Live formatting (composer): typed markers become styles, painted in place.
    live_format: bool,
    /// The live-format looks and text runs of the last frame, reused while unchanged.
    format_cache: std::cell::RefCell<element::FormatCache>,
    /// Repaints on a code font change, so the looks rebuild with it.
    _settings: gpui::Subscription,
}

/// Selection generation, text revision, End-of-row affinity and box size.
type Followed = (u64, u64, bool, gpui::Size<Pixels>);

/// A span of the text drawn as a token: its own font and colour over a
/// rounded fill.
#[derive(Clone, Debug, PartialEq)]
pub struct InputToken {
    /// Byte range of the text.
    pub range: Range<usize>,
    pub font_family: SharedString,
    pub color: gpui::Hsla,
    pub background: gpui::Hsla,
}

impl EventEmitter<TextInputEvent> for TextInput {}

impl Focusable for TextInput {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Edit {
    Typing,
    Other,
}

impl TextInput {
    pub fn new(cx: &mut Context<Self>) -> Self {
        let focus = cx.focus_handle();
        let (caret, caret_slot) = caret_view::new(focus.clone(), cx);
        Self {
            buf: Buffer::default(),
            history: History::default(),
            focus,
            placeholder: SharedString::default(),
            placeholder_color: None,
            laid: None,
            vertical_x: None,
            upstream_at: None,
            scroll: InputScroll::default(),
            followed: None,
            selecting: false,
            drag: None,
            intercept_down: false,
            space_after_paste: false,
            paste_joins: None,
            pasted: false,
            masked: false,
            single_line: false,
            aria_label: None,
            user_edit: false,
            last_typed: None,
            span_images: None,
            token: None,
            caret,
            caret_slot,
            rev: 0,
            code_menu: None,
            code_menu_closed: Default::default(),
            code_menu_focus: None,
            seen: None,
            caret_subs: Vec::new(),
            renders: 0,
            layout_writes: 0,
            live_format: false,
            format_cache: Default::default(),
            _settings: cx.observe_global::<settings::SettingsStore>(|this, cx| {
                if this.format_cache.borrow().code_font_changed(cx) {
                    cx.notify();
                }
            }),
        }
    }

    /// Turns live formatting on: typed markers (`*bold*`, `> `, a code fence) become styles,
    /// painted in place, and copy puts the markers on the clipboard. Off by default.
    pub fn set_live_format(&mut self, on: bool) {
        self.live_format = on;
    }

    /// How many times the live-format looks were rebuilt (for tests: a frame with no
    /// change reuses them).
    #[doc(hidden)]
    pub fn format_builds(&self) -> usize {
        self.format_cache.borrow().builds
    }

    /// The code block tokens the last frame's looks cover (for tests), in painted
    /// offsets.
    #[doc(hidden)]
    pub fn syntax_looks(&self) -> Vec<std::ops::Range<usize>> {
        self.format_cache.borrow().syntax_ranges()
    }

    /// Changes on every selection set, also one that lands where the caret already was.
    pub fn selection_generation(&self) -> u64 {
        self.buf.selection_generation()
    }

    /// The style ranges over the text.
    pub fn styles(&self) -> &Styles {
        self.buf.styles()
    }

    /// The inline styles the next typed text gets.
    pub fn pending_styles(&self) -> StyleSet {
        self.buf.pending()
    }

    /// Toggles `kind` on the selection (one undo step), or for the next typed text at a
    /// caret (block kinds toggle the caret's line).
    pub fn toggle_style(&mut self, kind: StyleKind, cx: &mut Context<Self>) {
        let before = self.snapshot();
        if self.buf.toggle_style(kind).is_some() {
            self.code_menu = None;
            self.history.record(before, false);
            self.user_edit = true;
            self.last_typed = None;
            cx.emit(TextInputEvent::Changed);
        }
        cx.notify();
    }

    fn code_list_focused(&self, window: &Window) -> bool {
        self.code_menu_focus
            .as_ref()
            .is_some_and(|l| l.has_focus(window))
    }

    /// Opens the language list of the code block starting at `start`, focused on
    /// its `current` language, or closes it.
    pub(crate) fn toggle_code_menu(
        &mut self,
        start: usize,
        current: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.code_menu_closed.take(&start) {
            self.code_menu = (self.code_menu != Some(start)).then_some(start);
            if self.code_menu.is_some() {
                self.code_menu_focus = Some(code_label::ListFocus::open(current, window, cx));
            }
        }
        cx.notify();
    }

    /// Opens the language list of the first code block with `query` typed, for
    /// screenshots.
    #[doc(hidden)]
    pub fn open_code_language_search(
        &mut self,
        query: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let styles = self.buf.styles();
        let Some(start) = styles.ranges(StyleKind::CodeBlock).first().map(|r| r.start) else {
            return;
        };
        let current = styles.language(start).unwrap_or("text");
        self.toggle_code_menu(start, current, window, cx);
        self.search_code_languages(query.to_string(), window, cx);
    }

    /// Filters the open language list by `query`.
    pub(super) fn search_code_languages(
        &mut self,
        query: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(list) = self.code_menu_focus.as_mut() {
            list.filter(query, window, cx);
            cx.notify();
        }
    }

    /// Closes the open language list; false when none was open.
    pub(crate) fn close_code_menu(&mut self, cx: &mut Context<Self>) -> bool {
        let open = self.code_menu.take().is_some();
        if open {
            cx.notify();
        }
        open
    }

    fn close_code_menu_outside(&mut self, cx: &mut Context<Self>) {
        if let Some(start) = self.code_menu {
            self.code_menu_closed.closed(start);
            self.close_code_menu(cx);
        }
    }

    /// Gives the code block starting at `start` the language `id` (one undo step).
    pub(crate) fn set_code_language(
        &mut self,
        start: usize,
        id: &'static str,
        cx: &mut Context<Self>,
    ) {
        let before = self.snapshot();
        self.buf.set_code_language(start, id);
        self.history.record(before, false);
        self.user_edit = true;
        self.last_typed = None;
        self.code_menu = None;
        cx.emit(TextInputEvent::Changed);
        cx.notify();
    }

    /// Loads marker text (a draft, an edit): the markers become styles, caret at the end,
    /// history cleared.
    pub fn set_composed_markup(
        &mut self,
        text: &str,
        spans: &[domain::ComposedSpan],
        cx: &mut Context<Self>,
    ) {
        let (plain, styles, spans) = live_format::parse(text, spans);
        self.buf.set_styled(&plain, styles, &spans);
        self.code_menu = None;
        self.history.clear();
        self.vertical_x = None;
        self.upstream_at = None;
        self.user_edit = false;
        self.last_typed = None;
        cx.emit(TextInputEvent::Changed);
        cx.notify();
    }

    /// The text with its styles written back as markers, and the spans moved to match.
    pub fn composed_markup(&self) -> (String, Vec<domain::ComposedSpan>) {
        live_format::serialize(self.buf.text(), self.buf.styles(), self.buf.spans())
    }

    fn restart_caret(&self, cx: &mut App) {
        self.caret.update(cx, |c, cx| c.restart(cx));
    }

    /// Draws the input again once this draw is done, restarting the caret or
    /// stopping its timer.
    fn redraw_after_draw(&self, restart: bool, cx: &mut Context<Self>) {
        if !restart {
            self.caret.update(cx, |c, _| c.stop());
        }
        cx.spawn(async move |this, cx| {
            this.update(cx, |t, cx| {
                cx.notify();
                if restart {
                    t.restart_caret(cx);
                }
            })
        })
        .detach();
    }

    /// [`Self::restart_caret`] from inside a draw (render, focus events),
    /// where a notify schedules no frame: it runs once the draw is done.
    fn restart_caret_after_draw(&self, cx: &mut App) {
        let caret = self.caret.clone();
        cx.spawn(async move |cx| caret.update(cx, |c, cx| c.restart(cx)))
            .detach();
    }

    #[doc(hidden)]
    pub fn caret_opacity_for_test(&self, cx: &App) -> f32 {
        self.caret.read(cx).opacity()
    }

    #[doc(hidden)]
    pub fn caret_timer_armed_for_test(&self, cx: &App) -> bool {
        self.caret.read(cx).timer_armed()
    }

    #[doc(hidden)]
    pub fn caret_renders_for_test(&self, cx: &App) -> usize {
        self.caret.read(cx).renders()
    }

    #[doc(hidden)]
    pub fn layout_writes_for_test(&self) -> usize {
        self.layout_writes
    }

    #[doc(hidden)]
    pub fn renders_for_test(&self) -> usize {
        self.renders
    }

    /// Whether the last text change was the user's own edit (typing, paste,
    /// delete, undo) rather than a program setting the text (a restored draft).
    pub fn user_edit(&self) -> bool {
        self.user_edit
    }

    /// The range the platform typed on the last change; `None` for paste, an
    /// insert via [`Self::insert_span`], undo and a restored draft.
    pub(crate) fn typed_range(&self) -> Option<Range<usize>> {
        self.last_typed.clone()
    }

    /// Paints an image in place of a span's text when `f` returns one and the
    /// image cache is loaded. The default (`None`) paints every span as text.
    pub fn set_span_images(&mut self, f: SpanImages) {
        self.span_images = Some(f);
    }

    pub(crate) fn has_span_images(&self) -> bool {
        self.span_images.is_some()
    }

    pub(crate) fn span_image(&self, inline: &domain::Inline, cx: &App) -> Option<domain::ImageRef> {
        self.span_images.as_ref().and_then(|f| f(inline, cx))
    }

    pub fn text(&self) -> &str {
        self.buf.text()
    }

    pub fn selection(&self) -> Selection {
        self.buf.selection()
    }

    /// The picked mentions and custom emoji in the text, as atomic byte ranges.
    pub fn spans(&self) -> &[domain::ComposedSpan] {
        self.buf.spans()
    }

    /// The caret, when nothing is selected.
    pub fn caret(&self) -> Option<usize> {
        let s = self.buf.selection();
        s.is_empty().then_some(s.head)
    }

    /// Shows bullets instead of the text (a secret). The value stays readable through
    /// [`Self::text`] for the host, but never reaches the clipboard or the IME.
    pub fn set_masked(&mut self, on: bool) {
        self.masked = on;
    }

    /// Keeps the text on one line: newlines in pasted or committed text become spaces.
    pub fn set_single_line(&mut self, on: bool) {
        self.single_line = on;
    }

    /// The accessible name of the input (a field with a visible label beside it).
    pub fn set_aria_label(&mut self, label: impl Into<gpui::SharedString>) {
        self.aria_label = Some(label.into());
    }

    /// The accessible name set with [`Self::set_aria_label`].
    pub fn aria_label(&self) -> Option<&gpui::SharedString> {
        self.aria_label.as_ref()
    }

    /// Whether Tab reaches the input (the Settings search field). Off by
    /// default, as a text input is usually entered by clicking or a shortcut.
    pub fn set_tab_stop(&mut self, on: bool) {
        self.focus = self.focus.clone().tab_stop(on);
    }

    fn one_line(&self, s: &str) -> String {
        if self.single_line {
            s.replace("\r\n", " ").replace(['\r', '\n'], " ")
        } else {
            s.to_string()
        }
    }

    /// While set, Down is propagated to the host instead of moving the caret.
    pub fn set_intercept_down(&mut self, on: bool) {
        self.intercept_down = on;
    }

    /// Takes `r` out of the text without an undo step, and out of the undo
    /// history: the host turned it into something else (a search pill).
    pub(crate) fn extract(&mut self, r: Range<usize>, cx: &mut Context<Self>) {
        self.note_splices();
        let sel = self.buf.selection();
        self.buf.replace(r.clone(), "");
        // Not an edit to undo: the history learns of it by `strip`.
        self.buf.take_splices();
        let moved = |p: usize| {
            if p <= r.start {
                p
            } else {
                r.start.max(p.saturating_sub(r.len()))
            }
        };
        self.buf.set_selection(moved(sel.anchor), moved(sel.head));
        self.history.strip(r);
        let now = self.snapshot();
        self.history.drop_unchanged(&now);
        self.vertical_x = None;
        self.upstream_at = None;
        self.last_typed = None;
        self.rev += 1;
        cx.emit(TextInputEvent::Changed);
        cx.notify();
    }

    /// Replaces `r` with `label` as one atomic span: deleting any of it deletes all of it.
    pub fn insert_span(
        &mut self,
        r: Range<usize>,
        label: &str,
        inline: domain::Inline,
        cx: &mut Context<Self>,
    ) {
        self.apply(Edit::Other, cx, |b| b.insert_span(r, label, inline));
    }

    /// Removes the span over exactly `r` (a link, say), keeping its text. Undoable.
    pub fn remove_span(&mut self, r: Range<usize>, cx: &mut Context<Self>) {
        self.apply(Edit::Other, cx, |b| {
            b.unlink(r);
        });
    }

    /// Where `r` (bytes) is painted, to anchor a popover; `None` before the first paint.
    pub fn range_bounds(&self, r: Range<usize>) -> Option<Bounds<Pixels>> {
        self.fresh_layout()?.bounds_of(r)
    }

    /// Replaces `r` (bytes) with `s`; the caret goes after it.
    pub fn replace_range(&mut self, r: Range<usize>, s: &str, cx: &mut Context<Self>) {
        self.apply(Edit::Other, cx, |b| {
            let with = b.styles_over(&r);
            b.replace_with(r, s, with);
        });
    }

    /// Whether an IME composition is in progress.
    pub fn is_composing(&self) -> bool {
        self.buf.marked().is_some()
    }

    /// Draws `token` as a token (`None` clears it). Set while the host
    /// renders; an unchanged token is not copied again.
    pub fn set_token(&mut self, token: Option<InputToken>) {
        if self.token != token {
            self.token = token;
        }
    }

    /// The span drawn as a token, if any.
    pub fn token(&self) -> Option<&InputToken> {
        self.token.as_ref()
    }

    /// Draws the placeholder in `color` (a field on a dark ground, such as
    /// the sidebar's, where the theme's muted text is too faint).
    pub fn set_placeholder_color(&mut self, color: gpui::Hsla) {
        self.placeholder_color = Some(color);
    }

    /// The grey text shown while empty. Set while the host renders, so it takes no repaint.
    pub fn set_placeholder(&mut self, p: impl Into<SharedString>) {
        self.placeholder = p.into();
    }

    /// [`Self::set_placeholder`] for a host that sets it on every render: an
    /// unchanged text is not copied again.
    pub fn set_placeholder_str(&mut self, p: &str) {
        if self.placeholder.as_ref() != p {
            self.placeholder = SharedString::from(p.to_string());
        }
    }

    /// Moves the caret one row up (the host's Up key when it has nothing else to do).
    pub fn move_up(&mut self, cx: &mut Context<Self>) {
        self.vertical(false, false, cx);
    }

    /// Replaces the text (a restored draft, an edit): caret at the end, history cleared.
    pub fn set_text(&mut self, s: &str, cx: &mut Context<Self>) {
        if self.buf.text() == s && !self.is_composing() {
            self.buf.set_selection(s.len(), s.len());
            self.history.clear();
            self.last_typed = None;
            cx.notify();
            return;
        }
        self.buf.set_text(s);
        self.history.clear();
        self.vertical_x = None;
        self.upstream_at = None;
        self.user_edit = false;
        self.last_typed = None;
        self.rev += 1;
        self.code_menu = None;
        cx.emit(TextInputEvent::Changed);
        cx.notify();
    }

    /// Replaces the text and its spans (a restored draft): caret at the end, history cleared.
    pub fn set_composed(
        &mut self,
        s: &str,
        spans: &[domain::ComposedSpan],
        cx: &mut Context<Self>,
    ) {
        self.buf.set_text_with_spans(s, spans);
        self.history.clear();
        self.vertical_x = None;
        self.upstream_at = None;
        self.user_edit = false;
        self.last_typed = None;
        self.rev += 1;
        self.code_menu = None;
        cx.emit(TextInputEvent::Changed);
        cx.notify();
    }

    /// Applies `edits` (`(range, replacement)`, ordered from the end of the text to its
    /// start) as one undo step, then selects `select`.
    pub fn edit_ranges(
        &mut self,
        edits: &[(Range<usize>, String)],
        select: Range<usize>,
        cx: &mut Context<Self>,
    ) {
        self.apply(Edit::Other, cx, |b| {
            for (r, s) in edits {
                b.replace_with(r.clone(), s, StyleSet::EMPTY);
            }
            b.set_selection(select.start, select.end);
        });
    }

    /// Selects `r` (bytes, snapped to char boundaries).
    pub fn select(&mut self, r: Range<usize>, cx: &mut Context<Self>) {
        self.history.break_run();
        self.buf.set_selection(r.start, r.end);
        self.vertical_x = None;
        self.upstream_at = None;
        cx.notify();
    }

    /// A newline typed by the host's newline key: it converts a typed fence like a typed
    /// newline does, and on an empty quoted line it ends the quote instead.
    pub fn insert_newline(&mut self, cx: &mut Context<Self>) {
        if self.live_format
            && let Some(caret) = self.caret()
            && live_format::is_empty_quote_line(self.buf.styles(), self.buf.text(), caret)
        {
            self.apply(Edit::Other, cx, |b| b.unstyle_line(StyleKind::Quote));
            return;
        }
        let r = self.buf.selection().range();
        self.apply_typed(Edit::Other, None, true, cx, |b| b.replace(r, "\n"));
    }

    pub fn replace_selection(&mut self, s: &str, cx: &mut Context<Self>) {
        let r = self.buf.selection().range();
        self.apply(Edit::Other, cx, |b| b.replace(r, s));
    }

    /// Puts `code` over the selection as a code block of the fence language `lang`.
    pub fn insert_code_block(
        &mut self,
        code: &str,
        lang: Option<&'static str>,
        cx: &mut Context<Self>,
    ) {
        self.apply(Edit::Other, cx, |b| b.insert_code_block(code, lang));
    }

    /// Commits a composition in progress, keeping what was typed.
    pub fn commit_composition(&mut self, cx: &mut Context<Self>) {
        if self.buf.marked().is_some() {
            self.buf.unmark();
            self.history.break_run();
            // The text is final now: hosts that waited for the commit act.
            cx.emit(TextInputEvent::Changed);
            cx.notify();
        }
    }

    #[doc(hidden)]
    pub fn focus_handle_for_test(&self) -> FocusHandle {
        self.focus.clone()
    }

    /// Runs one edit: history, change event, repaint.
    fn apply(&mut self, kind: Edit, cx: &mut Context<Self>, f: impl FnOnce(&mut Buffer)) {
        self.apply_typed(kind, None, false, cx, f);
    }

    /// [`Self::apply`] for a change the platform typed, recording its range so
    /// the host can react to the text as typed.
    fn apply_typed(
        &mut self,
        kind: Edit,
        typed: Option<Range<usize>>,
        convert: bool,
        cx: &mut Context<Self>,
        f: impl FnOnce(&mut Buffer),
    ) {
        self.note_splices();
        if !self.is_composing() {
            let before = self.snapshot();
            self.history.record(before, kind == Edit::Typing);
        }
        f(&mut self.buf);
        self.note_splices();
        self.vertical_x = None;
        self.upstream_at = None;
        self.user_edit = true;
        self.last_typed = typed;
        self.rev += 1;
        self.code_menu = None;
        if convert && self.live_format && !self.is_composing() {
            self.convert_typed();
        }
        cx.emit(TextInputEvent::Changed);
        cx.notify();
    }

    /// Hands the buffer's changes to the undo history.
    fn note_splices(&mut self) {
        let splices = self.buf.take_splices();
        self.history.edited(splices);
    }

    fn snapshot(&self) -> Snapshot {
        Snapshot {
            text: self.buf.text().to_string(),
            sel: self.buf.selection(),
            spans: self.buf.spans().to_vec(),
            styles: self.buf.styles().clone(),
        }
    }

    /// After a typed character: turns a completed marker into style. The raw markers
    /// are recorded as their own undo step first, so one undo brings them back.
    fn convert_typed(&mut self) {
        let Some(caret) = self.caret() else { return };
        let Some(c) = live_format::detect_conversion(
            self.buf.text(),
            caret,
            self.buf.styles(),
            self.buf.spans(),
        ) else {
            return;
        };
        self.history.break_run();
        let raw = self.snapshot();
        self.history.record(raw, false);
        self.buf.apply_conversion(&c);
        self.note_splices();
        self.last_typed = None;
    }

    fn move_head(&mut self, head: usize, extend: bool, cx: &mut Context<Self>) {
        self.history.break_run();
        self.upstream_at = None;
        let anchor = if extend {
            self.buf.selection().anchor
        } else {
            head
        };
        self.buf.set_selection(anchor, head);
        cx.notify();
    }

    /// Left or right by one cluster; without shift a selection collapses to its edge.
    fn step(&mut self, forward: bool, extend: bool, cx: &mut Context<Self>) {
        let s = self.buf.selection();
        self.vertical_x = None;
        self.upstream_at = None;
        let head = if !extend && !s.is_empty() {
            let r = s.range();
            if forward { r.end } else { r.start }
        } else if forward {
            self.buf.next_boundary(s.head)
        } else {
            self.buf.prev_boundary(s.head)
        };
        self.move_head(head, extend, cx);
    }

    fn word(&mut self, forward: bool, extend: bool, cx: &mut Context<Self>) {
        let h = self.buf.selection().head;
        let head = if self.masked {
            // A masked value gives no word boundaries away.
            if forward { self.buf.text().len() } else { 0 }
        } else if forward {
            self.buf.word_right(h)
        } else {
            self.buf.word_left(h)
        };
        self.vertical_x = None;
        self.upstream_at = None;
        self.move_head(head, extend, cx);
    }

    /// Start or end of the visual row (of the hard line when nothing wraps).
    fn line_edge(&mut self, end: bool, extend: bool, cx: &mut Context<Self>) {
        let h = self.buf.selection().head;
        let (head, upstream) = match self.wrapped_layout() {
            Some(l) => l.row_edge(h, end, self.caret_upstream()),
            None if end => (self.buf.line_end(h), false),
            None => (self.buf.line_start(h), false),
        };
        self.vertical_x = None;
        self.upstream_at = None;
        self.move_head(head, extend, cx);
        // Collapsed at a wrap boundary, the caret stays on this row.
        self.upstream_at = (upstream && !extend).then_some(head);
    }

    /// One row up or down: through the layout when the text wraps or has several lines,
    /// otherwise by hard line (same column, first and last line stop at the text edge).
    fn vertical(&mut self, down: bool, extend: bool, cx: &mut Context<Self>) {
        let h = self.buf.selection().head;
        if let Some(l) = self.wrapped_layout() {
            let (head, x, upstream) = l.vertical(h, down, self.vertical_x, self.caret_upstream());
            self.move_head(head, extend, cx);
            self.vertical_x = x;
            self.upstream_at = (upstream && !extend).then_some(head);
            return;
        }
        let head = if down {
            let end = self.buf.line_end(h);
            if end >= self.buf.text().len() {
                end
            } else {
                self.column_on(end + 1, self.column_of(h))
            }
        } else {
            let start = self.buf.line_start(h);
            if start == 0 {
                0
            } else {
                self.column_on(self.buf.line_start(start - 1), self.column_of(h))
            }
        };
        self.move_head(head, extend, cx);
    }

    /// Characters between the start of the hard line and `i`.
    fn column_of(&self, i: usize) -> usize {
        self.buf.text()[self.buf.line_start(i)..self.buf.snap(i)]
            .chars()
            .count()
    }

    /// The offset `col` characters into the hard line starting at `start` (clamped to its end).
    fn column_on(&self, start: usize, col: usize) -> usize {
        let end = self.buf.line_end(start);
        self.buf.text()[start..end]
            .char_indices()
            .nth(col)
            .map_or(end, |(b, _)| start + b)
    }

    /// Whether the caret sits at the end of the row before its offset.
    fn caret_upstream(&self) -> bool {
        let s = self.buf.selection();
        s.is_empty() && self.upstream_at == Some(s.head)
    }

    #[doc(hidden)]
    pub fn scroll_y_for_test(&self) -> Pixels {
        self.scroll.get().y
    }

    #[doc(hidden)]
    pub fn caret_row_for_test(&self) -> Option<usize> {
        self.fresh_layout()?
            .row_of(self.buf.selection().head, self.caret_upstream())
    }

    /// The painted layout when it still has more than one row.
    fn wrapped_layout(&self) -> Option<&Laid> {
        self.fresh_layout().filter(|l| l.rows() > 1)
    }

    /// The painted layout when it still matches the text.
    fn fresh_layout(&self) -> Option<&Laid> {
        self.laid.as_ref().filter(|l| l.matches(self.buf.text()))
    }

    fn doc_edge(&mut self, end: bool, extend: bool, cx: &mut Context<Self>) {
        let head = if end { self.buf.text().len() } else { 0 };
        self.vertical_x = None;
        self.upstream_at = None;
        self.move_head(head, extend, cx);
    }

    fn delete_range(&mut self, r: Range<usize>, cx: &mut Context<Self>) {
        if !r.is_empty() {
            self.apply(Edit::Other, cx, |b| b.replace(r, ""));
        }
    }

    fn backspace(&mut self, cx: &mut Context<Self>) {
        let s = self.buf.selection();
        // At the start of a quoted or code block line the first Backspace takes the
        // block style off that line; the text stays.
        if self.live_format
            && s.is_empty()
            && !self.is_composing()
            && let Some(kind) =
                live_format::block_at_line_start(self.buf.styles(), self.buf.text(), s.head)
        {
            self.apply(Edit::Other, cx, |b| b.unstyle_line(kind));
            return;
        }
        let r = if s.is_empty() {
            self.buf.prev_boundary(s.head)..s.head
        } else {
            s.range()
        };
        self.delete_range(r, cx);
    }

    fn delete_forward(&mut self, cx: &mut Context<Self>) {
        let s = self.buf.selection();
        let r = if s.is_empty() {
            s.head..self.buf.next_boundary(s.head)
        } else {
            s.range()
        };
        self.delete_range(r, cx);
    }

    fn delete_word_left(&mut self, cx: &mut Context<Self>) {
        let s = self.buf.selection();
        let r = if s.is_empty() && self.masked {
            0..s.head
        } else if s.is_empty() {
            self.buf.word_left(s.head)..s.head
        } else {
            s.range()
        };
        self.delete_range(r, cx);
    }

    fn delete_word_right(&mut self, cx: &mut Context<Self>) {
        let s = self.buf.selection();
        let r = if s.is_empty() && self.masked {
            s.head..self.buf.text().len()
        } else if s.is_empty() {
            s.head..self.buf.word_right(s.head)
        } else {
            s.range()
        };
        self.delete_range(r, cx);
    }

    /// Start or end of the visual row holding the caret (the hard line when
    /// nothing wraps), the same edge [`Self::line_edge`] uses.
    fn caret_row_edge(&self, end: bool) -> usize {
        let h = self.buf.selection().head;
        match self.wrapped_layout() {
            Some(l) => l.row_edge(h, end, self.caret_upstream()).0,
            None if end => self.buf.line_end(h),
            None => self.buf.line_start(h),
        }
    }

    fn delete_to_line_start(&mut self, cx: &mut Context<Self>) {
        let s = self.buf.selection();
        if !s.is_empty() {
            self.delete_range(s.range(), cx);
            return;
        }
        let start = self.caret_row_edge(false);
        let r = if start == s.head {
            self.buf.prev_boundary(s.head)..s.head
        } else {
            start..s.head
        };
        self.delete_range(r, cx);
    }

    fn delete_to_line_end(&mut self, cx: &mut Context<Self>) {
        let s = self.buf.selection();
        if !s.is_empty() {
            self.delete_range(s.range(), cx);
            return;
        }
        let end = self.caret_row_edge(true);
        let r = if end == s.head {
            s.head..self.buf.next_boundary(s.head)
        } else {
            s.head..end
        };
        self.delete_range(r, cx);
    }

    /// The selection as copied: with its markers when live formatting is on.
    fn selected_text(&self) -> Option<String> {
        let r = self.buf.selection().range();
        if r.is_empty() {
            return None;
        }
        if self.live_format {
            return Some(
                live_format::serialize_range(
                    self.buf.text(),
                    self.buf.styles(),
                    self.buf.spans(),
                    r,
                )
                .0,
            );
        }
        Some(self.buf.text()[r].to_string())
    }

    fn copy(&mut self, cx: &mut Context<Self>) {
        if self.masked {
            return;
        }
        if let Some(t) = self.selected_text() {
            cx.write_to_clipboard(ClipboardItem::new_string(t));
        }
    }

    fn cut(&mut self, cx: &mut Context<Self>) {
        if self.masked {
            return;
        }
        if let Some(t) = self.selected_text() {
            cx.write_to_clipboard(ClipboardItem::new_string(t));
            let r = self.buf.selection().range();
            self.delete_range(r, cx);
        }
    }

    fn paste(&mut self, cx: &mut Context<Self>) {
        let Some(item) = cx.read_from_clipboard() else {
            // Nothing to read here (the browser app, whose clipboard arrives
            // with the page's own paste event): leave the key to the browser.
            cx.propagate();
            return;
        };
        if let Some(t) = item.text() {
            self.paste_text(&t, cx);
        }
    }

    /// Pastes `t` over the selection as one undo step.
    fn paste_text(&mut self, t: &str, cx: &mut Context<Self>) {
        let mut t = if self.single_line {
            self.one_line(t.trim())
        } else {
            t.replace("\r\n", "\n").replace('\r', "\n")
        };
        if std::mem::take(&mut self.space_after_paste) {
            t.push(' ');
        }
        self.replace_selection(&t, cx);
    }

    fn restore(&mut self, s: Snapshot, cx: &mut Context<Self>) {
        self.buf.restore(s.text, s.sel, s.spans, s.styles);
        self.user_edit = true;
        self.vertical_x = None;
        self.upstream_at = None;
        self.last_typed = None;
        self.rev += 1;
        self.code_menu = None;
        cx.emit(TextInputEvent::Changed);
        cx.notify();
    }

    fn undo(&mut self, cx: &mut Context<Self>) {
        let cur = self.snapshot();
        if let Some(s) = self.history.undo(cur) {
            self.restore(s, cx);
        }
    }

    fn redo(&mut self, cx: &mut Context<Self>) {
        let cur = self.snapshot();
        if let Some(s) = self.history.redo(cur) {
            self.restore(s, cx);
        }
    }

    // Mouse, called by the element with positions in window coordinates.

    pub(crate) fn mouse_down(
        &mut self,
        p: Point<Pixels>,
        clicks: usize,
        shift: bool,
        cx: &mut Context<Self>,
    ) {
        self.restart_caret(cx);
        let Some(l) = self.fresh_layout() else {
            return;
        };
        match clicks {
            0 | 1 => {
                let i = l.index_at(p);
                self.selecting = true;
                self.move_head(i, shift, cx);
            }
            2 => {
                let r = l.word_at(p);
                self.selecting = true;
                self.select_range(r, cx);
            }
            _ => {
                // A hard line, whatever the layout wraps it into.
                let i = l.index_at(p);
                let r = self.buf.line_start(i)..self.buf.line_end(i);
                self.selecting = true;
                self.select_range(r, cx);
            }
        }
        self.vertical_x = None;
        self.upstream_at = None;
    }

    pub(crate) fn mouse_drag(&mut self, p: Point<Pixels>, cx: &mut Context<Self>) {
        if !self.selecting {
            return;
        }
        // Past the edge of a scrollable box each frame scrolls and selects
        // (see the text element), so a pointer held still keeps going.
        let s = self.scroll.get();
        let outside = p.y < s.viewport.top() || p.y > s.viewport.bottom();
        self.drag = (outside && s.max() > px(0.0)).then_some(p);
        if self.drag.is_some() {
            cx.notify();
            return;
        }
        if let Some(i) = self.fresh_layout().map(|l| l.index_at(p)) {
            let a = self.buf.selection().anchor;
            self.buf.set_selection(a, i);
            cx.notify();
        }
    }

    pub(crate) fn mouse_up(&mut self) {
        self.selecting = false;
        self.drag = None;
    }

    /// The wheel over the box. A box that scrolls keeps the event, also at its
    /// ends, so whatever is around it does not move.
    pub(crate) fn wheel(&mut self, dy: Pixels, cx: &mut Context<Self>) -> bool {
        let s = self.scroll.get();
        if s.max() <= px(0.0) {
            return false;
        }
        if self.scroll.scroll_to(s.y - dy) {
            cx.notify();
        }
        true
    }

    fn select_range(&mut self, r: Range<usize>, cx: &mut Context<Self>) {
        self.history.break_run();
        self.buf.set_selection(r.start, r.end);
        cx.notify();
    }

    fn set_laid(&mut self, laid: Laid) {
        self.laid = Some(laid);
    }
}

impl EntityInputHandler for TextInput {
    /// The platform hands over pasted text (the browser app's paste event).
    fn paste(&mut self, item: ClipboardItem, window: &mut Window, cx: &mut Context<Self>) {
        let Some(t) = item.text() else {
            return;
        };
        let Some(joins) = self.paste_joins else {
            self.replace_text_in_range(None, &t, window, cx);
            return;
        };
        self.space_after_paste = joins(self.text(), self.selection().range(), &t);
        self.pasted = true;
        self.paste_text(&t, cx);
    }

    fn text_for_range(
        &mut self,
        range_utf16: Range<usize>,
        adjusted: &mut Option<Range<usize>>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<String> {
        if self.masked {
            return None;
        }
        let r = self.buf.range_from_utf16(&range_utf16);
        *adjusted = Some(self.buf.range_to_utf16(&r));
        Some(self.buf.text()[r].to_string())
    }

    fn selected_text_range(
        &mut self,
        _: bool,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<UTF16Selection> {
        let s = self.buf.selection();
        Some(UTF16Selection {
            range: self.buf.range_to_utf16(&s.range()),
            reversed: s.head < s.anchor,
        })
    }

    fn marked_text_range(&self, _: &mut Window, _: &mut Context<Self>) -> Option<Range<usize>> {
        self.buf.marked().map(|r| self.buf.range_to_utf16(&r))
    }

    fn unmark_text(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        self.commit_composition(cx);
    }

    fn replace_text_in_range(
        &mut self,
        range_utf16: Option<Range<usize>>,
        text: &str,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let r = range_utf16
            .map(|r| self.buf.range_from_utf16(&r))
            .or_else(|| self.buf.marked())
            .unwrap_or_else(|| self.buf.selection().range());
        let typing = r.is_empty() && !text.contains('\n') && !self.is_composing();
        let kind = if typing { Edit::Typing } else { Edit::Other };
        // One typed character (a newline too) may complete a marker; a composition
        // commit, a paste and a replaced selection never do.
        let single = r.is_empty() && !self.is_composing() && text.chars().count() == 1;
        let text = self.one_line(text);
        if typing {
            let typed = r.start..r.start + text.len();
            self.apply_typed(kind, Some(typed), single, cx, |b| b.replace(r, &text));
        } else {
            self.apply_typed(kind, None, single, cx, |b| b.replace(r, &text));
        }
    }

    fn replace_and_mark_text_in_range(
        &mut self,
        range_utf16: Option<Range<usize>>,
        new_text: &str,
        new_selected_utf16: Option<Range<usize>>,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let r = range_utf16
            .map(|r| self.buf.range_from_utf16(&r))
            .or_else(|| self.buf.marked())
            .unwrap_or_else(|| self.buf.selection().range());
        // Byte offsets inside the new text, from the platform's UTF-16 ones.
        let select = new_selected_utf16.map(|s| {
            let u = |o: usize| utf16_to_utf8_offset(new_text, o);
            u(s.start)..u(s.end)
        });
        self.apply(Edit::Other, cx, |b| b.replace_and_mark(r, new_text, select));
    }

    fn bounds_for_range(
        &mut self,
        range_utf16: Range<usize>,
        _element_bounds: Bounds<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        let r = self.buf.range_from_utf16(&range_utf16);
        self.fresh_layout()?.bounds_of(r)
    }

    fn character_index_for_point(
        &mut self,
        point: Point<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<usize> {
        let i = self.fresh_layout()?.index_at(point);
        Some(self.buf.byte_to_utf16(i))
    }
}

impl Render for TextInput {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.renders += 1;
        if self.caret_subs.is_empty() {
            // Focus and activation decide whether the caret blinks, so the
            // input draws again; they are reported while drawing.
            self.caret_subs
                .push(cx.on_focus_in(&self.focus, window, |t, _, cx| {
                    t.redraw_after_draw(true, cx)
                }));
            self.caret_subs
                .push(cx.on_blur(&self.focus, window, |t, _, cx| {
                    t.redraw_after_draw(false, cx)
                }));
            self.caret_subs
                .push(cx.observe_window_activation(window, |t, window, cx| {
                    t.redraw_after_draw(window.is_window_active(), cx)
                }));
            // Any key shows the caret solid, also one an action consumes.
            let focus = self.focus.clone();
            let caret = self.caret.downgrade();
            self.caret_subs
                .push(cx.intercept_keystrokes(move |_, window, cx| {
                    if focus.is_focused(window) {
                        caret.update(cx, |c, cx| c.restart(cx)).ok();
                    }
                }));
        }
        // The caret view exists only while it can blink; otherwise the text
        // element paints a solid caret and an idle redraw costs nothing more.
        let blinking = self.focus.is_focused(window)
            && window.is_window_active()
            && motion(cx) != Motion::Frozen
            && !cx.reduce_motion()
            && crate::caret::caret_blink(cx).is_some();
        let acted = (self.buf.selection(), self.buf.marked(), self.rev);
        if self.seen.as_ref() != Some(&acted) {
            self.seen = Some(acted);
            // A key restarted the caret before this draw, which then shows it
            // solid already: a second restart would cost every key a frame.
            if self.buf.selection().is_empty() && !self.caret_slot.restarted() {
                self.restart_caret_after_draw(cx);
            }
            // A selection places no caret, so its view drops the timer.
        }
        // The language list closed with the focus still on it: the draft takes it.
        if self.code_menu.is_none()
            && let Some(list) = self.code_menu_focus.take()
            && list.has_focus(window)
        {
            window.focus(&self.focus, cx);
        }
        let colors = cx.theme().colors();
        let me = cx.entity();
        let mut root = div()
            .id("text-input")
            .key_context(KEY_CONTEXT)
            .track_focus(&self.focus)
            .relative()
            .w_full()
            .text_color(colors.text)
            .debug_selector(|| "text-input".into());
        // A field is a node of its own in the accessibility tree once it has a
        // name: the one set with `set_aria_label`, else its placeholder (as a
        // web field without a label is named by its placeholder).
        let name = self
            .aria_label
            .as_ref()
            .or((!self.placeholder.is_empty()).then_some(&self.placeholder));
        // Built only while an assistive technology listens (turning it on
        // redraws every view), so a field costs nothing otherwise.
        if let Some(label) = name.filter(|_| window.is_a11y_active()) {
            root = root.role(gpui::Role::TextInput).aria_label(label.clone());
        }
        macro_rules! on {
            ($($action:ident => |$t:ident, $cx:ident| $body:expr),* $(,)?) => {
                $(root = root.on_action(cx.listener(|$t, _: &$action, window, $cx| {
                    // An editing key on the code language list is not for the draft.
                    if !$t.code_list_focused(window) {
                        $body
                    }
                }));)*
            };
        }
        on!(
            Left => |t, cx| t.step(false, false, cx),
            Right => |t, cx| t.step(true, false, cx),
            Up => |t, cx| t.vertical(false, false, cx),
            Down => |t, cx| {
                if t.intercept_down {
                    cx.propagate()
                } else {
                    t.vertical(true, false, cx)
                }
            },
            WordLeft => |t, cx| t.word(false, false, cx),
            WordRight => |t, cx| t.word(true, false, cx),
            LineStart => |t, cx| t.line_edge(false, false, cx),
            LineEnd => |t, cx| t.line_edge(true, false, cx),
            DocStart => |t, cx| t.doc_edge(false, false, cx),
            DocEnd => |t, cx| t.doc_edge(true, false, cx),
            SelectLeft => |t, cx| t.step(false, true, cx),
            SelectRight => |t, cx| t.step(true, true, cx),
            SelectUp => |t, cx| t.vertical(false, true, cx),
            SelectDown => |t, cx| t.vertical(true, true, cx),
            SelectWordLeft => |t, cx| t.word(false, true, cx),
            SelectWordRight => |t, cx| t.word(true, true, cx),
            SelectLineStart => |t, cx| t.line_edge(false, true, cx),
            SelectLineEnd => |t, cx| t.line_edge(true, true, cx),
            SelectDocStart => |t, cx| t.doc_edge(false, true, cx),
            SelectDocEnd => |t, cx| t.doc_edge(true, true, cx),
            SelectAll => |t, cx| {
                let n = t.buf.text().len();
                t.select(0..n, cx)
            },
            Backspace => |t, cx| t.backspace(cx),
            Delete => |t, cx| t.delete_forward(cx),
            DeleteWordLeft => |t, cx| t.delete_word_left(cx),
            DeleteWordRight => |t, cx| t.delete_word_right(cx),
            DeleteToLineStart => |t, cx| t.delete_to_line_start(cx),
            DeleteToLineEnd => |t, cx| t.delete_to_line_end(cx),
            Cut => |t, cx| t.cut(cx),
            Copy => |t, cx| t.copy(cx),
            Paste => |t, cx| t.paste(cx),
            Undo => |t, cx| t.undo(cx),
            Redo => |t, cx| t.redo(cx),
        );
        // A new press: the last one's "closed" mark no longer counts. Only listens
        // while there can be one, so an ordinary redraw allocates nothing for it.
        let mut root = root;
        if self.code_menu.is_some() || self.code_menu_closed.is_marked() {
            root =
                root.capture_any_mouse_down(cx.listener(|t, _, _, _| t.code_menu_closed.clear()));
        }
        let mut root = root.child(TextElement::new(me, MAX_ROWS, blinking));
        if !self.single_line && self.scroll.get().max() > px(0.0) {
            // Shows while scrolling or under the pointer. With motion frozen it
            // stays up, so screenshots do not depend on the clock.
            let mode = if motion(cx) == Motion::Frozen {
                ScrollbarMode::Always
            } else {
                ScrollbarMode::Hover
            };
            root = root.child(
                div()
                    .absolute()
                    .inset_0()
                    .debug_selector(|| "text-input-scrollbar".into())
                    .child(
                        Scrollbar::vertical(&self.scroll)
                            .id("text-input-scrollbar")
                            .mode(mode),
                    ),
            );
        }
        if blinking {
            root.child(self.caret.clone())
        } else {
            root
        }
    }
}

/// Convenience for hosts that own the entity.
pub fn new(cx: &mut App) -> Entity<TextInput> {
    cx.new(TextInput::new)
}

#[cfg(test)]
mod extract_tests {
    use gpui::{TestAppContext, VisualTestContext};

    use super::*;

    fn type_in(i: &Entity<TextInput>, vcx: &mut VisualTestContext, text: &str) {
        vcx.update(|w, cx| {
            i.update(cx, |t, cx| {
                for c in text.chars() {
                    t.replace_text_in_range(None, &c.to_string(), w, cx);
                }
            })
        });
    }

    /// Types `text`, then `filter` over `over`, extracts the filter and undoes
    /// once and redoes. Returns the text after the extraction, after the undo
    /// and after the redo.
    fn extracted(
        cx: &mut TestAppContext,
        text: &str,
        over: Range<usize>,
        filter: &str,
        paste: bool,
    ) -> (String, String, String) {
        cx.update(|cx| {
            themes::init_default(cx);
            crate::init(cx);
        });
        let (i, vcx) = cx.add_window_view(|_, cx| TextInput::new(cx));
        type_in(&i, vcx, text);
        i.update(vcx, |t, cx| t.select(over.clone(), cx));
        if paste {
            vcx.update(|w, cx| i.update(cx, |t, cx| t.replace_text_in_range(None, filter, w, cx)));
        } else {
            type_in(&i, vcx, filter);
        }
        let at = over.start;
        i.update(vcx, |t, cx| t.extract(at..at + filter.len(), cx));
        let now = i.read_with(vcx, |t, _| t.text().to_string());
        i.update(vcx, |t, cx| t.undo(cx));
        let undone = i.read_with(vcx, |t, _| t.text().to_string());
        i.update(vcx, |t, cx| t.redo(cx));
        (now, undone, i.read_with(vcx, |t, _| t.text().to_string()))
    }

    fn keeps(cx: &mut TestAppContext, text: &str, at: usize, filter: &str) {
        for paste in [false, true] {
            let (now, undone, redone) = extracted(cx, text, at..at, filter, paste);
            assert_eq!(now, text, "extracted, paste {paste}");
            // The undo takes back the typing of `text`, which the redo returns whole.
            assert_eq!(undone, "", "undone, paste {paste}");
            assert_eq!(redone, text, "redone, paste {paste}");
        }
    }

    #[gpui::test]
    fn find_me(cx: &mut TestAppContext) {
        keeps(cx, "find me", 0, "from:@ana ");
    }

    #[gpui::test]
    fn important(cx: &mut TestAppContext) {
        keeps(cx, "important", 0, "in:#x ");
    }

    #[gpui::test]
    fn deploy_failed(cx: &mut TestAppContext) {
        keeps(cx, "deploy failed", 7, "from:@ana ");
    }

    #[gpui::test]
    fn bug(cx: &mut TestAppContext) {
        keeps(cx, "bug", 0, "before:2026-01-01 ");
    }

    #[gpui::test]
    fn login(cx: &mut TestAppContext) {
        keeps(cx, "login", 0, "from:@ana ");
    }

    #[gpui::test]
    fn a_filter_over_the_whole_text(cx: &mut TestAppContext) {
        let (now, undone, _) = extracted(cx, "important", 0..9, "in:#x ", false);
        assert_eq!(now, "");
        assert_eq!(undone, "important");
    }
}
