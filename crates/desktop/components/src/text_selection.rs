//! Selecting text in a message with the mouse and copying it.
//!
//! A view (the timeline, the thread panel) keeps one [`TextSelection`]: at
//! most one message has selected text, and the selection stays inside it. The
//! rich text renderer hands every text it draws to a [`Parts`] list in reading
//! order, with what goes between it and the text before it in a copy (a new
//! line, a list marker). [`selectable`] wraps the message's body: a press on
//! it starts a selection, and [`listener`], once per view, follows the drag
//! and drops the selection on the next press.
//!
//! Rows without a selection pay for the list and one press listener; only the
//! row with the selection wraps its texts to paint the ground under them.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::Arc;

use domain::RichText;
use gpui::{
    AnyElement, App, Bounds, CursorStyle, DispatchPhase, Element, ElementId, EntityId,
    GlobalElementId, Hitbox, HitboxBehavior, Hsla, InspectorElementId, IntoElement, LayoutId,
    MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, Pixels, Point, Position,
    SharedString, Style, TextLayout, Window, fill, point, px, size,
};
use smallvec::SmallVec;
use unicode_segmentation::UnicodeSegmentation as _;

/// The break opportunity the renderer puts inside long tokens; never copied.
const ZWSP: char = '\u{200b}';

/// Where a part is on screen.
#[derive(Clone)]
pub(crate) enum Place {
    /// Shaped text: any of its characters can be selected.
    Text(TextLayout),
    /// An inline image (a custom emoji), selected whole; the element that
    /// draws it records its bounds here.
    Atom(Rc<Cell<Bounds<Pixels>>>),
}

/// One text of a message, in reading order.
#[derive(Clone)]
pub(crate) struct Part {
    /// The text as laid out, with the renderer's break opportunities.
    text: SharedString,
    /// The end of what can be selected (an "(edited)" mark cannot).
    len: usize,
    /// Where the renderer padded inline code, in order; never copied.
    pads: Vec<usize>,
    place: Place,
    /// What separates it from the part before it in a copy; empty when both
    /// are on one line.
    gap: &'static str,
    /// Its list marker or check box, as text.
    lead: SharedString,
}

/// Most messages are one text, kept without an allocation per frame.
type List = SmallVec<[Part; 1]>;

/// The texts of a message being rendered.
pub(crate) struct Parts {
    list: RefCell<List>,
    gap: Cell<&'static str>,
    lead: RefCell<SharedString>,
}

impl Default for Parts {
    fn default() -> Self {
        Parts {
            list: RefCell::default(),
            gap: Cell::new("\n"),
            lead: RefCell::default(),
        }
    }
}

impl Parts {
    /// What separates the next part from the one before it, a new line unless
    /// this says otherwise.
    pub fn gap(&self, gap: &'static str) {
        self.gap.set(gap);
    }

    /// The marker of the next part.
    pub fn lead(&self, lead: SharedString) {
        *self.lead.borrow_mut() = lead;
    }

    /// Adds a part and returns its index.
    pub fn push(&self, text: SharedString, len: usize, pads: Vec<usize>, place: Place) -> usize {
        let mut list = self.list.borrow_mut();
        list.push(Part {
            text,
            len,
            pads,
            place,
            gap: self.gap.replace("\n"),
            lead: self.lead.take(),
        });
        list.len() - 1
    }

    /// How many parts there are so far.
    pub fn len(&self) -> usize {
        self.list.borrow().len()
    }
}

/// A caret: the part and the byte offset in its text.
type Caret = (usize, usize);

/// How far a press selects at once.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
enum Unit {
    #[default]
    Character,
    Word,
    Paragraph,
}

#[derive(Default)]
struct State {
    /// The message with the selection (see `rich_text::element_key`).
    key: Option<usize>,
    /// What that message held when it was pressed (see
    /// [`TextSelection::follow`]).
    content: Option<Arc<RichText>>,
    parts: List,
    unit: Unit,
    /// What the press selected, which every extension keeps.
    anchor: (Caret, Caret),
    /// What is under the pointer now.
    head: (Caret, Caret),
    /// Where the button went down.
    pressed: Point<Pixels>,
    /// The button is down.
    dragging: bool,
    /// The pointer left the place of the press: the release ends a drag and
    /// is not a click.
    dragged: bool,
}

impl State {
    fn range(&self) -> Option<(Caret, Caret)> {
        self.key?;
        let from = self.anchor.0.min(self.head.0);
        let to = self.anchor.1.max(self.head.1);
        (from < to).then_some((from, to))
    }
}

/// The selected text of a view's messages. A clone is the same selection.
#[derive(Clone)]
pub struct TextSelection {
    state: Rc<RefCell<State>>,
    view: EntityId,
}

impl TextSelection {
    /// The selection of `view`, which is repainted when it changes.
    pub fn new(view: EntityId) -> Self {
        TextSelection {
            state: Rc::default(),
            view,
        }
    }

    /// Whether some text is selected.
    pub fn is_active(&self) -> bool {
        self.state.borrow().range().is_some()
    }

    /// The selected text as plain text.
    pub fn text(&self) -> Option<String> {
        let s = self.state.borrow();
        let (from, to) = s.range()?;
        let mut out = String::new();
        for ix in from.0..=to.0 {
            let part = s.parts.get(ix)?;
            let start = if ix == from.0 { from.1 } else { 0 };
            let end = if ix == to.0 { to.1 } else { part.len };
            if ix > from.0 {
                out.push_str(part.gap);
            }
            // A list keeps its markers; part of one item is only its text.
            let whole_start = ix > from.0 || (start == 0 && to.0 > from.0);
            if whole_start && (end > 0 || ix < to.0 || part.len == 0) {
                out.push_str(&part.lead);
            }
            let kept = |(i, c): &(usize, char)| *c != ZWSP && !part.pads.contains(&(start + i));
            let chars = part.text.get(start..end)?.char_indices();
            out.extend(chars.filter(kept).map(|(_, c)| c));
        }
        (!out.is_empty()).then_some(out)
    }

    /// Whether the click being handled is the end of a drag over the text.
    pub(crate) fn ends_drag(&self) -> bool {
        self.state.borrow().dragged
    }

    /// Whether the click being handled selected text or ended a drag, so it
    /// is not a click on the link or the row under it.
    pub(crate) fn takes_click(&self) -> bool {
        self.ends_drag() || self.is_active()
    }

    /// Whether a message was pressed whose content is not known yet.
    pub(crate) fn is_new(&self) -> bool {
        let s = self.state.borrow();
        s.key.is_some() && s.content.is_none()
    }

    /// Drops the selection when its message is gone or holds something else.
    /// `content` gives what the message with a key holds now, and is asked
    /// only while there is one: a row that is scrolled out is not drawn, so
    /// it cannot notice.
    pub(crate) fn follow(
        &self,
        content: impl FnOnce(usize, &App) -> Option<Arc<RichText>>,
        cx: &mut App,
    ) {
        let Some(key) = self.state.borrow().key else {
            return;
        };
        let now = content(key, cx);
        let mut s = self.state.borrow_mut();
        let same = match (&now, &s.content) {
            (Some(now), Some(old)) => Arc::ptr_eq(now, old) || now == old,
            (now, _) => now.is_some(),
        };
        if same {
            s.content = now;
        } else {
            drop(s);
            self.clear(cx);
        }
    }

    /// Drops the selection.
    pub fn clear(&self, cx: &mut App) {
        let shown = self.is_active();
        *self.state.borrow_mut() = State::default();
        if shown {
            cx.notify(self.view);
        }
    }

    /// Puts the selected text on the clipboard; false without a selection.
    pub fn copy(&self, cx: &mut App) -> bool {
        match self.text() {
            Some(text) => {
                cx.write_to_clipboard(gpui::ClipboardItem::new_string(text));
                true
            }
            None => false,
        }
    }

    /// Whether message `key` has the selection.
    pub(crate) fn is_in(&self, key: usize) -> bool {
        let s = self.state.borrow();
        s.key == Some(key) && s.range().is_some()
    }

    fn press(&self, key: usize, parts: &[Part], event: &MouseDownEvent, cx: &mut App) {
        let mut s = self.state.borrow_mut();
        if event.modifiers.shift && s.key == Some(key) {
            s.parts = parts.iter().cloned().collect();
            s.pressed = event.position;
            s.dragging = true;
            s.dragged = false;
            drop(s);
            self.drag(event.position, cx);
            return;
        }
        let unit = match event.click_count {
            0 | 1 => Unit::Character,
            2 => Unit::Word,
            _ => Unit::Paragraph,
        };
        let Some(at) = pick(parts, event.position, unit) else {
            return;
        };
        *s = State {
            key: Some(key),
            content: None,
            parts: parts.iter().cloned().collect(),
            unit,
            anchor: at,
            head: at,
            pressed: event.position,
            dragging: true,
            dragged: false,
        };
        // Also without a selection yet: see `Follow::paint`.
        cx.notify(self.view);
    }

    /// The pointer moved with the button down: a drag once it is away from the
    /// press, as a hand moves a little during a click.
    fn moved(&self, position: Point<Pixels>, cx: &mut App) {
        {
            let mut s = self.state.borrow_mut();
            let by = position - s.pressed;
            if !s.dragged && by.x.abs().max(by.y.abs()) < themes::metrics::SPACE_2 {
                return;
            }
            s.dragged = true;
        }
        self.drag(position, cx);
    }

    fn drag(&self, position: Point<Pixels>, cx: &mut App) {
        let mut s = self.state.borrow_mut();
        let Some(head) = pick(&s.parts, position, s.unit) else {
            return;
        };
        if s.head != head {
            s.head = head;
            cx.notify(self.view);
        }
    }
}

/// Whether the click being handled is the end of a drag over the text of
/// `selection`: it must not press the control under it.
pub(crate) fn ends_drag(selection: Option<&TextSelection>) -> bool {
    selection.is_some_and(TextSelection::ends_drag)
}

/// What a pointer at `position` selects: the nearest part's caret, word or
/// paragraph.
fn pick(parts: &[Part], position: Point<Pixels>, unit: Unit) -> Option<(Caret, Caret)> {
    let away = |low: Pixels, high: Pixels, at: Pixels| (low - at).max(at - high).max(px(0.0));
    let distance = |p: &Part| {
        let b = match &p.place {
            Place::Text(layout) => layout.bounds(),
            Place::Atom(bounds) => bounds.get(),
        };
        (
            away(b.top(), b.bottom(), position.y),
            away(b.left(), b.right(), position.x),
        )
    };
    let mut best: Option<(usize, (Pixels, Pixels))> = None;
    for (ix, part) in parts.iter().enumerate() {
        let d = distance(part);
        if best.is_none_or(|(_, b)| d < b) {
            best = Some((ix, d));
        }
    }
    let (ix, _) = best?;
    let part = &parts[ix];
    let layout = match &part.place {
        Place::Text(layout) => layout,
        Place::Atom(bounds) => {
            if unit != Unit::Character {
                return Some(((ix, 0), (ix, part.len)));
            }
            let after = position.x > bounds.get().center().x;
            let at = (ix, if after { part.len } else { 0 });
            return Some((at, at));
        }
    };
    let bounds = layout.bounds();
    // On the very edge between two lines the layout finds neither, so look a
    // hair above it.
    let above = position.y - layout.line_height() * 0.01;
    let inside = point(position.x, above.max(bounds.top().min(position.y)));
    let found = if position.y >= bounds.bottom() {
        Err(part.len)
    } else {
        layout.index_for_position(inside)
    };
    let (over, exact) = match found {
        Ok(i) => (i.min(part.len), true),
        Err(i) => (i.min(part.len), false),
    };
    Some(match unit {
        Unit::Character => {
            let mut at = over;
            // Past the middle of a character the caret goes after it.
            if exact
                && let Some(g) = part.text[..part.len]
                    .get(over..)
                    .and_then(|t| t.graphemes(true).next())
                && let Some(a) = layout.position_for_index(over)
                && let Some(b) = layout.position_for_index(over + g.len())
                && a.y == b.y
                && position.x > a.x + (b.x - a.x) / 2.0
            {
                at = over + g.len();
            }
            ((ix, at), (ix, at))
        }
        Unit::Word => {
            let word = word_at(&part.text[..part.len], over);
            ((ix, word.start), (ix, word.end))
        }
        Unit::Paragraph => paragraph_at(parts, ix, over),
    })
}

/// The word (or the run of spaces or the sign) at `at`; the last one when `at`
/// is the end. Break opportunities the renderer added do not end a word.
fn word_at(text: &str, at: usize) -> std::ops::Range<usize> {
    let wordy = |w: &str| w.chars().any(|c| c.is_alphanumeric() || c == '_');
    let mut word = 0..0;
    let mut joins = false;
    for (start, piece) in text.split_word_bound_indices() {
        let zwsp = piece.chars().all(|c| c == ZWSP);
        let continues = joins && (zwsp || wordy(piece) && text[..start].ends_with(ZWSP));
        if !continues {
            if word.end > at {
                break;
            }
            word.start = start;
        }
        word.end = start + piece.len();
        joins = zwsp && continues || wordy(piece);
    }
    word
}

/// The paragraph around offset `at` of part `ix`: up to the new lines around
/// it, over the parts that share its line (text around an emoji).
fn paragraph_at(parts: &[Part], ix: usize, at: usize) -> (Caret, Caret) {
    let text = |ix: usize| &parts[ix].text[..parts[ix].len];
    let mut from = (ix, at);
    loop {
        if let Some(n) = text(from.0)[..from.1].rfind('\n') {
            from.1 = n + 1;
            break;
        }
        from.1 = 0;
        if from.0 == 0 || !parts[from.0].gap.is_empty() {
            break;
        }
        from = (from.0 - 1, parts[from.0 - 1].len);
    }
    let mut to = (ix, at);
    loop {
        if let Some(n) = text(to.0)[to.1..].find('\n') {
            to.1 += n;
            break;
        }
        to.1 = parts[to.0].len;
        if parts.get(to.0 + 1).is_none_or(|p| !p.gap.is_empty()) {
            break;
        }
        to = (to.0 + 1, 0);
    }
    (from, to)
}

/// Follows a drag wherever the pointer goes in the window, and drops the
/// selection when a press starts anywhere: one per view, painted with it.
pub(crate) fn listener(selection: &TextSelection) -> impl IntoElement + use<> {
    Follow(selection.clone())
}

/// Takes no room and draws nothing; an element of its own because a canvas
/// allocates for its closures on every frame.
struct Follow(TextSelection);

impl Element for Follow {
    type RequestLayoutState = ();
    type PrepaintState = ();

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static std::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, ()) {
        let style = Style {
            position: Position::Absolute,
            ..Style::default()
        };
        (window.request_layout(style, [], cx), ())
    }

    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        _: Bounds<Pixels>,
        _: &mut (),
        _: &mut Window,
        _: &mut App,
    ) {
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        _: Bounds<Pixels>,
        _: &mut (),
        _: &mut (),
        window: &mut Window,
        _: &mut App,
    ) {
        // Always there: a drag may start and move before the next paint.
        let drag = self.0.clone();
        window.on_mouse_event(move |ev: &MouseMoveEvent, phase, _, cx| {
            if phase != DispatchPhase::Capture || !drag.state.borrow().dragging {
                return;
            }
            if ev.pressed_button == Some(MouseButton::Left) {
                drag.moved(ev.position, cx);
            } else {
                // The button came up outside the window, or before a paint.
                let mut s = drag.state.borrow_mut();
                s.dragging = false;
                s.dragged = false;
            }
        });
        // A press repaints the view, so an untouched one pays for no more.
        if self.0.state.borrow().key.is_none() {
            return;
        }
        let press = self.0.clone();
        window.on_mouse_event(move |ev: &MouseDownEvent, phase, _, cx| {
            // Before the pressed message starts its own. With shift the
            // press extends the selection.
            if phase == DispatchPhase::Capture
                && ev.button == MouseButton::Left
                && !ev.modifiers.shift
            {
                press.clear(cx);
            }
        });
        let release = self.0.clone();
        window.on_mouse_event(move |ev: &MouseUpEvent, phase, _, cx| {
            if phase == DispatchPhase::Capture && ev.button == MouseButton::Left {
                release.state.borrow_mut().dragging = false;
                // The click handlers under the pointer still ask for it.
                let state = Rc::clone(&release.state);
                cx.defer(move |_| state.borrow_mut().dragged = false);
            }
        });
    }
}

/// The body of message `key`, whose `parts` a press selects in.
pub(crate) fn selectable(
    child: AnyElement,
    key: usize,
    parts: Parts,
    selection: &TextSelection,
) -> AnyElement {
    let parts = parts.list.into_inner();
    if parts.is_empty() {
        return child;
    }
    Selectable {
        child,
        key,
        parts,
        selection: selection.clone(),
    }
    .into_any_element()
}

struct Selectable {
    child: AnyElement,
    key: usize,
    parts: List,
    selection: TextSelection,
}

impl Element for Selectable {
    type RequestLayoutState = ();
    type PrepaintState = Hitbox;

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static std::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, ()) {
        (self.child.request_layout(window, cx), ())
    }

    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) -> Hitbox {
        // Before the child's, so its links and buttons keep their cursors.
        let hitbox = window.insert_hitbox(bounds, HitboxBehavior::Normal);
        self.child.prepaint(window, cx);
        hitbox
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        _: Bounds<Pixels>,
        _: &mut (),
        hitbox: &mut Hitbox,
        window: &mut Window,
        cx: &mut App,
    ) {
        let (key, parts) = (self.key, std::mem::take(&mut self.parts));
        {
            let mut s = self.selection.state.borrow_mut();
            if s.key == Some(key) {
                let same = s.parts.len() == parts.len()
                    && (s.parts.iter().zip(&parts))
                        .all(|(a, b)| a.len == b.len && a.text == b.text);
                if same {
                    // The texts were laid out again: drag over these.
                    s.parts = parts.clone();
                } else {
                    // The message changed under the selection.
                    *s = State::default();
                }
            }
        }
        window.set_cursor_style(CursorStyle::IBeam, hitbox);
        let (selection, hitbox) = (self.selection.clone(), hitbox.clone());
        window.on_mouse_event(move |ev: &MouseDownEvent, phase, window, cx| {
            if phase == DispatchPhase::Bubble
                && ev.button == MouseButton::Left
                && hitbox.is_hovered(window)
            {
                selection.press(key, &parts, ev, cx);
            }
        });
        self.child.paint(window, cx);
    }
}

/// Draws part `ix` of the message with the selection: the selected ground
/// under `child`.
pub(crate) fn painted(
    child: AnyElement,
    ix: usize,
    text: SharedString,
    place: Place,
    color: Hsla,
    selection: &TextSelection,
) -> AnyElement {
    Painted {
        child,
        ix,
        text,
        place,
        ground: Some((color, selection.clone())),
    }
    .into_any_element()
}

/// Records where `child`, an inline image, is drawn in `bounds`, and paints
/// the selected ground under it.
pub(crate) fn atom(
    child: AnyElement,
    ix: usize,
    bounds: Rc<Cell<Bounds<Pixels>>>,
    ground: Option<(Hsla, TextSelection)>,
) -> AnyElement {
    Painted {
        child,
        ix,
        text: SharedString::default(),
        place: Place::Atom(bounds),
        ground,
    }
    .into_any_element()
}

struct Painted {
    child: AnyElement,
    ix: usize,
    text: SharedString,
    place: Place,
    ground: Option<(Hsla, TextSelection)>,
}

impl Element for Painted {
    type RequestLayoutState = ();
    type PrepaintState = ();

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static std::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, ()) {
        (self.child.request_layout(window, cx), ())
    }

    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        if let Place::Atom(cell) = &self.place {
            cell.set(bounds);
        }
        self.child.prepaint(window, cx);
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        _: Bounds<Pixels>,
        _: &mut (),
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        if let Some((color, selection)) = &self.ground {
            for r in self.selected_rows(selection) {
                window.paint_quad(fill(r, *color));
            }
        }
        self.child.paint(window, cx);
    }
}

impl Painted {
    /// The boxes of this part's selected text, one per row.
    fn selected_rows(&self, selection: &TextSelection) -> Vec<Bounds<Pixels>> {
        let s = selection.state.borrow();
        let (Some((from, to)), Some(part)) = (s.range(), s.parts.get(self.ix)) else {
            return Vec::new();
        };
        if self.ix < from.0 || self.ix > to.0 {
            return Vec::new();
        }
        let start = if self.ix == from.0 { from.1 } else { 0 };
        let end = if self.ix == to.0 { to.1 } else { part.len };
        match &self.place {
            Place::Atom(bounds) if start < end => vec![bounds.get()],
            Place::Atom(_) => Vec::new(),
            Place::Text(_) if start >= end => {
                // A blank line inside the selection shows a sliver, so the
                // selection reads as one.
                if part.len > 0 || self.ix == from.0 || self.ix == to.0 {
                    return Vec::new();
                }
                let Place::Text(layout) = &self.place else {
                    return Vec::new();
                };
                let origin = layout.bounds().origin;
                vec![Bounds::new(
                    point(origin.x, origin.y),
                    size(themes::metrics::SPACE_2, layout.line_height()),
                )]
            }
            Place::Text(layout) => crate::chip::row_rects(
                &self.text,
                start..end,
                |i| layout.position_for_index(i),
                layout.bounds().left(),
                layout.line_height(),
            ),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn part(text: &'static str, gap: &'static str, lead: &'static str) -> Part {
        Part {
            text: text.into(),
            len: text.len(),
            pads: Vec::new(),
            place: Place::Atom(Rc::default()),
            gap,
            lead: lead.into(),
        }
    }

    fn selected(parts: Vec<Part>, from: Caret, to: Caret) -> Option<String> {
        let s = TextSelection {
            state: Rc::new(RefCell::new(State {
                key: Some(1),
                parts: parts.into(),
                anchor: (from, from),
                head: (to, to),
                ..State::default()
            })),
            view: EntityId::from(1u64),
        };
        s.text()
    }

    #[test]
    fn a_word_ends_at_spaces_and_signs_but_not_at_added_breaks() {
        let word = |t: &str, at| t[word_at(t, at)].to_string();
        assert_eq!(word("one two_b, x", 5), "two_b");
        assert_eq!(word("one two_b, x", 3), " ");
        assert_eq!(word("one two", 7), "two");
        assert_eq!(word("", 0), "");
        let long = "go abcdefgh\u{200b}ijklmnop\u{200b}qr now";
        for at in [4, 15, 25] {
            assert_eq!(word(long, at), "abcdefgh\u{200b}ijklmnop\u{200b}qr");
        }
    }

    #[test]
    fn a_paragraph_spans_the_parts_on_its_line() {
        let parts = [
            part("a\nb ", "\n", ""),
            part(":wave:", "", ""),
            part(" c\nd", "", ""),
            part("e", "\n", ""),
        ];
        assert_eq!(paragraph_at(&parts, 2, 1), ((0, 2), (2, 2)));
        assert_eq!(paragraph_at(&parts, 0, 0), ((0, 0), (0, 1)));
        assert_eq!(paragraph_at(&parts, 3, 1), ((3, 0), (3, 1)));
    }

    #[test]
    fn a_copy_has_new_lines_and_markers_and_no_added_breaks() {
        let parts = || {
            vec![
                part("one", "\n", "\u{2022} "),
                part("t\u{200b}wo", "\n", "\u{2022} "),
            ]
        };
        assert_eq!(
            selected(parts(), (0, 0), (1, 6)).as_deref(),
            Some("\u{2022} one\n\u{2022} two")
        );
        // Dragging up is the same as dragging down.
        assert_eq!(
            selected(parts(), (1, 1), (0, 1)).as_deref(),
            Some("ne\n\u{2022} t")
        );
        assert_eq!(selected(parts(), (0, 0), (0, 3)).as_deref(), Some("one"));
        assert_eq!(selected(parts(), (0, 1), (0, 1)), None);
    }
}
