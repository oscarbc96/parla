//! A generic keyboard-first picker: a query field over a delegate's matches.
//! The quick switcher is one delegate; others reuse the view.

use std::cell::Cell;
use std::rc::Rc;

use gpui::{
    AnyElement, App, Context, Entity, EventEmitter, FocusHandle, Focusable, IntoElement,
    KeyDownEvent, Pixels, Render, SharedString, Window, canvas, div, prelude::*,
};
use themes::ActiveTheme;
use themes::metrics::{
    ICON_SIZE_SM, ICON_SIZE_XL, LAYOUT_SWITCHER_INPUT_HEIGHT, SPACE_2, SPACE_3, SPACE_4, SPACE_5,
    SPACE_6, SPACE_10, font_size_md, font_size_xl, font_size_xs, radius_lg, radius_md, radius_xs,
};

use crate::caret_bar::CaretBar;
use crate::emoji_picker::{
    Confirm, ConfirmInSplit, Dismiss, SelectNext, SelectPrev, TEXT_KEY_CONTEXT,
};
use crate::icon::{Icon, IconName};
use crate::motion::{self, Slide};
use crate::search_field;

/// What a picker does with pasted text.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PasteOutcome {
    Insert,
    Handled,
    Close,
}

/// What a picker lists and does with a choice.
pub trait PickerDelegate: 'static {
    type Item;
    /// Recomputes the matches for `query` (called on every edit).
    fn update_matches(&mut self, query: &str, cx: &mut App);
    fn matches(&self) -> &[Self::Item];
    /// A section caption to draw before match `i`, when it starts a group.
    fn render_group(&self, _i: usize, _cx: &mut App) -> Option<AnyElement> {
        None
    }
    fn render_item(&self, i: usize, selected: bool, cx: &mut App) -> AnyElement;
    /// The match highlighted after the matches change (0: the first).
    fn initial_selected(&self) -> usize {
        0
    }
    /// The user chose match `i`.
    fn confirm(&mut self, i: usize, cx: &mut App);
    /// The user chose match `i` for a new pane. `false` when the delegate
    /// opens nothing beside: the key is left to others.
    fn confirm_in_split(&mut self, _i: usize, _cx: &mut App) -> bool {
        false
    }
    fn placeholder(&self, _cx: &App) -> String {
        String::new()
    }
    fn empty_text(&self, _cx: &App) -> String {
        String::new()
    }
    /// A line under the matches, such as a search that failed.
    fn status(&self, _cx: &App) -> Option<SharedString> {
        None
    }
    /// Handles pasted text; by default it is inserted into the query.
    fn paste(&mut self, _text: &str, _window: &mut Window, _cx: &mut App) -> PasteOutcome {
        PasteOutcome::Insert
    }
    /// Extra footer hints: the key to type and what it does (the quick
    /// switcher's "@ people" and "> commands").
    fn footer_hints(&self, _cx: &App) -> Vec<(&'static str, String)> {
        Vec::new()
    }
    /// Whether the picker rises as it appears and its highlight slides.
    fn rises(&self) -> bool {
        false
    }
}

/// Emitted by [`Picker`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PickerEvent {
    /// Match `i` was chosen (the delegate has been told); the host closes the picker.
    Confirmed(usize),
    Dismissed,
}

/// Rows shown at once; the list scrolls by windowing, so a long match list
/// costs nothing to draw.
pub const MAX_ROWS: usize = 10;

/// Top (from the list's) and height of each row shown, as last painted.
type Rows = Rc<Cell<[Option<(Pixels, Pixels)>; MAX_ROWS]>>;

pub struct Picker<D: PickerDelegate> {
    delegate: D,
    query: String,
    selected: usize,
    focus: FocusHandle,
    caret: Entity<CaretBar>,
    renders: usize,
    rows: Rows,
    list_top: Rc<Cell<Pixels>>,
}

impl<D: PickerDelegate> EventEmitter<PickerEvent> for Picker<D> {}

impl<D: PickerDelegate> Picker<D> {
    pub fn new(mut delegate: D, cx: &mut Context<Self>) -> Self {
        delegate.update_matches("", cx);
        let focus = cx.focus_handle();
        let selected = delegate.initial_selected();
        Self {
            caret: CaretBar::new(focus.clone(), cx),
            renders: 0,
            rows: Rows::default(),
            list_top: Rc::default(),
            delegate,
            query: String::new(),
            selected,
            focus,
        }
    }

    pub fn delegate(&self) -> &D {
        &self.delegate
    }

    /// Changes the delegate (new items arrived), then matches the query again.
    pub fn update_delegate(&mut self, cx: &mut Context<Self>, f: impl FnOnce(&mut D)) {
        f(&mut self.delegate);
        self.delegate.update_matches(&self.query, cx);
        let n = self.delegate.matches().len();
        self.selected = self.selected.min(n.saturating_sub(1));
        cx.notify();
    }

    pub fn query(&self) -> &str {
        &self.query
    }

    #[doc(hidden)]
    pub fn caret_opacity_for_test(&self, cx: &App) -> f32 {
        self.caret.read(cx).opacity_for_test()
    }

    #[doc(hidden)]
    pub fn caret_timer_armed_for_test(&self, cx: &App) -> bool {
        self.caret.read(cx).timer_armed_for_test()
    }

    #[doc(hidden)]
    pub fn caret_renders_for_test(&self, cx: &App) -> usize {
        self.caret.read(cx).renders_for_test()
    }

    #[doc(hidden)]
    pub fn renders_for_test(&self) -> usize {
        self.renders
    }

    /// Index of the highlighted match.
    pub fn selected(&self) -> usize {
        self.selected
    }

    /// Highlights match `i` (clamped to the matches).
    pub fn select(&mut self, i: usize, cx: &mut Context<Self>) {
        self.selected = i.min(self.delegate.matches().len().saturating_sub(1));
        cx.notify();
    }

    /// Replaces the query and recomputes the matches.
    pub fn set_query(&mut self, q: impl Into<String>, cx: &mut Context<Self>) {
        self.query = q.into();
        self.caret.update(cx, |c, cx| c.restart(cx));
        self.delegate.update_matches(&self.query, cx);
        self.selected = self.delegate.initial_selected();
        cx.notify();
    }

    /// Chooses the highlighted match (nothing when there is none).
    pub fn confirm(&mut self, cx: &mut Context<Self>) {
        let i = self.selected;
        if i >= self.delegate.matches().len() {
            return;
        }
        self.delegate.confirm(i, cx);
        cx.emit(PickerEvent::Confirmed(i));
    }

    fn confirm_in_split(&mut self, cx: &mut Context<Self>) {
        let i = self.selected;
        if i < self.delegate.matches().len() && self.delegate.confirm_in_split(i, cx) {
            cx.emit(PickerEvent::Confirmed(i));
        } else {
            cx.propagate();
        }
    }

    pub fn dismiss(&mut self, cx: &mut Context<Self>) {
        cx.emit(PickerEvent::Dismissed);
    }

    fn step(&mut self, delta: isize, cx: &mut Context<Self>) {
        let n = self.delegate.matches().len();
        if n > 0 {
            self.selected = (self.selected as isize + delta).clamp(0, n as isize - 1) as usize;
        }
        cx.notify();
    }

    fn on_key_down(&mut self, ev: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        self.caret.update(cx, |c, cx| c.restart(cx));
        let k = &ev.keystroke;
        let m = &k.modifiers;
        if (m.platform || m.control) && k.key == "v" {
            if let Some(text) = cx.read_from_clipboard().and_then(|c| c.text()) {
                match self.delegate.paste(&text, window, cx) {
                    PasteOutcome::Handled => return,
                    PasteOutcome::Close => {
                        cx.emit(PickerEvent::Dismissed);
                        return;
                    }
                    PasteOutcome::Insert => {}
                }
                let joined = text.split_whitespace().collect::<Vec<_>>().join(" ");
                let q = format!("{}{joined}", self.query);
                self.set_query(q, cx);
            }
            return;
        }
        let Some(edit) = search_field::edit(k, cfg!(target_os = "macos")) else {
            return;
        };
        let mut q = self.query.clone();
        search_field::apply(&mut q, edit);
        self.set_query(q, cx);
        cx.stop_propagation();
    }
}

impl<D: PickerDelegate> Focusable for Picker<D> {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl<D: PickerDelegate> Render for Picker<D> {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.renders += 1;
        let theme = cx.theme().clone();
        let colors = theme.colors();
        let tokens = themes::parla_tokens(&theme);
        let n = self.delegate.matches().len();
        let start = (self.selected + 1).saturating_sub(MAX_ROWS);
        let rises = self.delegate.rises();
        // The highlight slides between rows: it moves as a row number, placed
        // where the rows were last painted (their heights differ).
        let mut highlight = None;
        if rises {
            let (at, moving) = motion::glide("picker-glide", self.selected as f32, window, cx);
            let rows = self.rows.get();
            let slot = |i: f32| {
                (i as usize)
                    .checked_sub(start)
                    .and_then(|s| rows.get(s).copied().flatten())
            };
            if moving && let (Some(a), Some(b)) = (slot(at.floor()), slot(at.ceil())) {
                let f = at.fract();
                highlight = Some((a.0 + (b.0 - a.0) * f, a.1 + (b.1 - a.1) * f));
            }
        }
        let field = search_field::query_and_caret(
            self.query.clone(),
            || self.delegate.placeholder(cx),
            colors.text_muted,
            self.caret.clone(),
            ICON_SIZE_XL,
        );
        let mut list = div()
            .id("picker-list")
            .debug_selector(|| "picker-list".into())
            .flex()
            .flex_col()
            .pt(SPACE_2)
            .pb(SPACE_4)
            .when(rises, |d| {
                let top = self.list_top.clone();
                d.relative().child(
                    canvas(move |b, _, _| top.set(b.origin.y), |_, _, _, _| {})
                        .absolute()
                        .top_0()
                        .left_0()
                        .size_full(),
                )
            })
            .when_some(highlight, |d, (top, height)| {
                d.child(
                    div()
                        .debug_selector(|| "picker-highlight".into())
                        .absolute()
                        .top(top)
                        .left(SPACE_4)
                        .right(SPACE_4)
                        .h(height)
                        .rounded(radius_md())
                        .bg(colors.accent_soft),
                )
            });
        if n == 0 {
            list = list.child(
                div()
                    .px(SPACE_6)
                    .py(SPACE_6)
                    .text_size(font_size_md())
                    .text_color(colors.text_muted)
                    .child(self.delegate.empty_text(cx)),
            );
        }
        for i in start..n.min(start + MAX_ROWS) {
            if let Some(group) = self.delegate.render_group(i, cx) {
                list = list.child(group);
            }
            let selected = i == self.selected;
            let row = self.delegate.render_item(i, selected, cx);
            list = list.child(
                div()
                    .id(("picker-row", i))
                    .mx(SPACE_4)
                    .px(SPACE_5)
                    .py(SPACE_2)
                    .rounded(radius_md())
                    .cursor_pointer()
                    .when(selected && highlight.is_none(), |d| {
                        d.bg(colors.accent_soft)
                    })
                    .when(!selected, |d| d.hover(|s| s.bg(colors.element_hover)))
                    .child(row)
                    .when(rises, |d| {
                        let (rows, top) = (self.rows.clone(), self.list_top.clone());
                        d.relative().child(
                            canvas(
                                move |b, _, _| {
                                    let mut all = rows.get();
                                    all[i - start] = Some((b.origin.y - top.get(), b.size.height));
                                    rows.set(all);
                                },
                                |_, _, _, _| {},
                            )
                            .absolute()
                            .top_0()
                            .left_0()
                            .size_full(),
                        )
                    })
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.selected = i;
                        this.confirm(cx);
                    })),
            );
        }
        let hint = |key: &'static str, label: String| {
            div()
                .flex()
                .items_center()
                .gap(SPACE_3)
                .child(
                    div()
                        .px(SPACE_2)
                        .rounded(radius_xs())
                        .border(themes::metrics::border_width_hairline())
                        .border_color(colors.border)
                        .bg(colors.surface_background)
                        .text_color(colors.text)
                        .child(crate::keycap::glyph_row(
                            &key.into(),
                            ICON_SIZE_SM,
                            colors.text,
                            cx,
                        )),
                )
                .child(label)
        };
        let esc = crate::keycap::kbd("esc".into(), colors.border, colors.text_muted, cx)
            .debug_selector(|| "picker-esc".into())
            .bg(colors.surface_background);
        let footer = div()
            .flex()
            .items_center()
            .gap(SPACE_6)
            .h(SPACE_10)
            .px(SPACE_6)
            .rounded_b(radius_lg())
            .border_t(themes::metrics::border_width_hairline())
            .border_color(colors.border)
            .bg(tokens.bg_sunken)
            .text_size(font_size_xs())
            .text_color(tokens.text_subtle)
            .child(hint(
                crate::keycap::UP_DOWN,
                t!(cx, "picker-hint-navigate").into_owned(),
            ))
            .child(hint(
                crate::keycap::RETURN,
                t!(cx, "picker-hint-select").into_owned(),
            ))
            .child(hint("esc", t!(cx, "picker-hint-close").into_owned()))
            .children(self.delegate.footer_hints(cx).into_iter().enumerate().map(
                |(i, (key, label))| {
                    hint(key, label).debug_selector(move || match i {
                        0 => "picker-hint-extra".into(),
                        i => format!("picker-hint-extra-{i}"),
                    })
                },
            ));
        let picker = div()
            .key_context(TEXT_KEY_CONTEXT)
            .track_focus(&self.focus)
            .on_key_down(cx.listener(Self::on_key_down))
            .on_action(cx.listener(|this, _: &Confirm, _, cx| this.confirm(cx)))
            .on_action(cx.listener(|this, _: &ConfirmInSplit, _, cx| this.confirm_in_split(cx)))
            .on_action(cx.listener(|this, _: &Dismiss, _, cx| this.dismiss(cx)))
            .on_action(cx.listener(|this, _: &SelectNext, _, cx| this.step(1, cx)))
            .on_action(cx.listener(|this, _: &SelectPrev, _, cx| this.step(-1, cx)))
            .flex()
            .flex_col()
            .w_full()
            .bg(colors.elevated_surface_background)
            .text_color(colors.text)
            .border(themes::metrics::border_width_hairline())
            .border_color(colors.border)
            .rounded(radius_lg())
            .shadow(crate::controls::shadow(crate::controls::Shadow::Lg))
            .overflow_hidden()
            .child(
                div()
                    .id("picker-field")
                    .debug_selector(|| "picker-field".into())
                    .flex()
                    .items_center()
                    .gap(SPACE_4)
                    .h(LAYOUT_SWITCHER_INPUT_HEIGHT)
                    .px(SPACE_6)
                    .text_size(font_size_xl())
                    .border_b(themes::metrics::border_width_hairline())
                    .border_color(colors.border)
                    .child(
                        div()
                            .debug_selector(|| "picker-search".into())
                            .flex_none()
                            .child(
                                Icon::new(IconName::Search)
                                    .size(ICON_SIZE_XL)
                                    .color(tokens.signal),
                            ),
                    )
                    .child(field)
                    .child(esc),
            )
            .child(list)
            .children(self.delegate.status(cx).map(|text| {
                div()
                    .id("picker-status")
                    .debug_selector(|| "picker-status".into())
                    .role(gpui::Role::Status)
                    .aria_label(text.clone())
                    .px(SPACE_6)
                    .pb(SPACE_4)
                    .text_size(font_size_xs())
                    .text_color(colors.text_muted)
                    .child(text)
            }))
            .child(footer);
        match rises
            .then(|| motion::popup("picker-rise", true, Slide::Above, window, cx))
            .flatten()
        {
            Some(sample) => sample.flat().wrap(picker).into_any_element(),
            None => picker.into_any_element(),
        }
    }
}
