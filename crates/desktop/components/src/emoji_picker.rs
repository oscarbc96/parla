//! Emoji picker: fuzzy search over `emojis` shortcodes and custom emoji, a
//! keyboard-navigable grid, skin tones and a "Recent" row the host seeds from the store.

use std::collections::HashMap;
use std::ops::Range;
use std::sync::Arc;

use domain::{CustomEmoji, EmojiRef, ImageRef};
use gpui::{
    AnyElement, App, Context, Entity, EventEmitter, FocusHandle, Focusable, IntoElement,
    KeyBinding, KeyDownEvent, Render, SharedString, UniformListScrollHandle, Window, actions, div,
    prelude::*, uniform_list,
};
use themes::{ActiveTheme, metrics};

use crate::caret_bar::CaretBar;
use crate::icon::{Icon, IconName};
use crate::motion;
use crate::reactions::{glyph, tooltip_shared};

actions!(
    picker,
    [
        Confirm,
        SelectNext,
        SelectPrev,
        SelectLeft,
        SelectRight,
        Dismiss
    ]
);

/// Key context of the picker view.
pub const KEY_CONTEXT: &str = "Picker";

/// Grid columns (arrow keys move by one, up/down by a row).
pub const COLUMNS: usize = 8;
/// Rows the grid shows before it scrolls; the rest are virtualised.
const GRID_ROWS: usize = 4;
const MAX_SHOWN: usize = 160;
const MAX_RECENT: usize = 16;

/// Registers the default picker key bindings.
pub fn init(cx: &mut App) {
    cx.bind_keys([
        KeyBinding::new("enter", Confirm, Some(KEY_CONTEXT)),
        KeyBinding::new("down", SelectNext, Some(KEY_CONTEXT)),
        KeyBinding::new("up", SelectPrev, Some(KEY_CONTEXT)),
        KeyBinding::new("left", SelectLeft, Some(KEY_CONTEXT)),
        KeyBinding::new("right", SelectRight, Some(KEY_CONTEXT)),
        KeyBinding::new("escape", Dismiss, Some(KEY_CONTEXT)),
    ]);
}

/// Emitted when the user confirms an emoji.
#[derive(Clone, Debug, PartialEq)]
pub struct EmojiPicked(pub EmojiRef);

/// Emitted when the picker is dismissed without a choice.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PickerDismissed;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PickerTab {
    Standard,
    Custom,
}

/// A category icon tab of the Standard emoji (the Popovers board's `.cat`).
/// Recent is the opening view: the Recent row over every emoji; the others
/// list one part of the set.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PickerCategory {
    Recent,
    Smileys,
    People,
    Objects,
    Symbols,
    Flags,
}

impl PickerCategory {
    /// Every category, in tab order.
    pub const ALL: [PickerCategory; 6] = [
        PickerCategory::Recent,
        PickerCategory::Smileys,
        PickerCategory::People,
        PickerCategory::Objects,
        PickerCategory::Symbols,
        PickerCategory::Flags,
    ];

    /// Whether `group` is listed under this category. Objects holds what the
    /// board has no tab for: nature, food, travel and activities too.
    pub fn holds(self, group: emojis::Group) -> bool {
        use emojis::Group as G;
        match self {
            PickerCategory::Recent => true,
            PickerCategory::Smileys => group == G::SmileysAndEmotion,
            PickerCategory::People => group == G::PeopleAndBody,
            PickerCategory::Objects => matches!(
                group,
                G::AnimalsAndNature
                    | G::FoodAndDrink
                    | G::TravelAndPlaces
                    | G::Activities
                    | G::Objects
            ),
            PickerCategory::Symbols => group == G::Symbols,
            PickerCategory::Flags => group == G::Flags,
        }
    }

    fn icon(self) -> IconName {
        match self {
            PickerCategory::Recent => IconName::Clock,
            PickerCategory::Smileys => IconName::Smile,
            PickerCategory::People => IconName::Users,
            PickerCategory::Objects => IconName::Zap,
            PickerCategory::Symbols => IconName::Star,
            PickerCategory::Flags => IconName::Globe,
        }
    }

    /// The tab's accessible name and tooltip.
    pub fn label(self, cx: &App) -> String {
        match self {
            PickerCategory::Recent => t!(cx, "picker-category-recent"),
            PickerCategory::Smileys => t!(cx, "picker-category-smileys"),
            PickerCategory::People => t!(cx, "picker-category-people"),
            PickerCategory::Objects => t!(cx, "picker-category-objects"),
            PickerCategory::Symbols => t!(cx, "picker-category-symbols"),
            PickerCategory::Flags => t!(cx, "picker-category-flags"),
        }
        .into_owned()
    }
}

/// Swatch of skin tone 1..=5, `None` for the default yellow: the Unicode
/// reference skin colours, content rather than chrome, the same in every theme.
// design: allow the return type, not a colour literal
fn tone_swatch(n: Option<u8>) -> gpui::Hsla {
    let hex = match n {
        Some(1) => 0xF7DECE,
        Some(2) => 0xF3D2A2,
        Some(3) => 0xD5AB88,
        Some(4) => 0xAF7E57,
        Some(5) => 0x7C533E,
        _ => 0xF5C26B,
    };
    // design: allow Unicode skin tone reference colours, content and not chrome
    gpui::rgb(hex).into()
}

/// Subsequence match score of `query` in `cand` (both compared lowercase); higher is better.
pub fn fuzzy_score(query: &str, cand: &str) -> Option<i32> {
    if query.is_empty() {
        return Some(0);
    }
    let q_len = query.chars().flat_map(char::to_lowercase).count();
    let (mut qi, mut score, mut prev, mut c_len) = (0usize, 0i32, None::<usize>, 0usize);
    let mut q_iter = query.chars().flat_map(char::to_lowercase).peekable();
    for (ci, ch) in cand.chars().flat_map(char::to_lowercase).enumerate() {
        c_len = ci + 1;
        if q_iter.peek() == Some(&ch) {
            q_iter.next();
            score += 10;
            if ci == 0 {
                score += 30;
            }
            if prev.is_some_and(|p| p + 1 == ci) {
                score += 15;
            }
            prev = Some(ci);
            qi += 1;
        }
    }
    if qi < q_len {
        return None;
    }
    if q_len == c_len
        && query
            .chars()
            .flat_map(char::to_lowercase)
            .eq(cand.chars().flat_map(char::to_lowercase))
    {
        score += 1000;
    }
    Some(score - (c_len - q_len) as i32)
}

/// A standard emoji under its first shortcode, so one emoji is one name whichever
/// alias the search matched or an older Recent entry kept (a reaction chip is
/// found by shortcode). Custom emoji and unknown glyphs are left as they are.
pub fn canonical(mut e: EmojiRef) -> EmojiRef {
    let code = e
        .unicode
        .as_deref()
        .and_then(emojis::get)
        .map(|g| g.with_skin_tone(emojis::SkinTone::Default).unwrap_or(g))
        .and_then(emojis::Emoji::shortcode);
    if let Some(code) = code {
        e.shortcode = code.into();
    }
    e
}

/// Whether `a` and `b` are the same emoji (a custom one never equals a standard one).
pub fn same_emoji(a: &EmojiRef, b: &EmojiRef) -> bool {
    a.shortcode == b.shortcode && a.unicode.is_some() == b.unicode.is_some()
}

/// `list` with every entry canonical and repeats dropped (first wins), so an old
/// Recent row that kept `thumbsup` and `+1` shows one emoji.
pub fn canonical_list(list: Vec<EmojiRef>) -> Vec<EmojiRef> {
    let mut out: Vec<EmojiRef> = Vec::with_capacity(list.len());
    for e in list.into_iter().map(canonical) {
        if !out.iter().any(|r| same_emoji(r, &e)) {
            out.push(e);
        }
    }
    out
}

fn tone(n: u8) -> Option<emojis::SkinTone> {
    Some(match n {
        1 => emojis::SkinTone::Light,
        2 => emojis::SkinTone::MediumLight,
        3 => emojis::SkinTone::Medium,
        4 => emojis::SkinTone::MediumDark,
        5 => emojis::SkinTone::Dark,
        _ => return None,
    })
}

pub struct EmojiPicker {
    query: String,
    custom: Vec<CustomEmoji>,
    /// Image of each custom emoji by shortcode, built once from `custom`.
    images: HashMap<Arc<str>, ImageRef>,
    custom_enabled: bool,
    tab: PickerTab,
    /// Category of the Standard tab; only an empty query lists by category.
    category: PickerCategory,
    skin_tone: Option<u8>,
    selected: usize,
    /// The keyboard selection is in the Recent row (at this index), not the grid.
    recent_sel: Option<usize>,
    /// Cached grid contents; rebuilt when query, tab or skin tone change.
    cache: Vec<EmojiRef>,
    /// `:shortcode:` tooltip of each cached cell, built with `cache`.
    labels: Vec<SharedString>,
    /// Emoji used in this workspace, newest first (the host persists them).
    recent: Vec<EmojiRef>,
    focus: FocusHandle,
    caret: Entity<CaretBar>,
    renders: usize,
    leaving: bool,
    /// Scroll of the grid, which keeps the keyboard selection in view.
    scroll: UniformListScrollHandle,
}

impl EventEmitter<EmojiPicked> for EmojiPicker {}
impl EventEmitter<PickerDismissed> for EmojiPicker {}

impl EmojiPicker {
    /// `custom_enabled` mirrors `Capabilities::custom_emoji`.
    pub fn new(custom: Vec<CustomEmoji>, custom_enabled: bool, cx: &mut Context<Self>) -> Self {
        let images = custom
            .iter()
            .map(|c| (c.shortcode.clone(), c.image.clone()))
            .collect();
        let focus = cx.focus_handle();
        let mut p = Self {
            caret: CaretBar::new(focus.clone(), cx),
            renders: 0,
            leaving: false,
            query: String::new(),
            custom,
            images,
            custom_enabled,
            tab: PickerTab::Standard,
            category: PickerCategory::Recent,
            skin_tone: None,
            selected: 0,
            recent_sel: None,
            cache: Vec::new(),
            labels: Vec::new(),
            recent: Vec::new(),
            focus,
            scroll: UniformListScrollHandle::new(),
        };
        p.refresh();
        p
    }

    /// Set by the host that fades the picker: a leaving one is drawn and gives
    /// no roles, labels or selection, and is no Tab stop.
    pub(crate) fn set_leaving(&mut self, leaving: bool, cx: &mut Context<Self>) {
        if self.leaving != leaving {
            self.leaving = leaving;
            cx.notify();
        }
    }

    pub fn tabs(&self) -> Vec<PickerTab> {
        if self.custom_enabled {
            vec![PickerTab::Standard, PickerTab::Custom]
        } else {
            vec![PickerTab::Standard]
        }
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

    pub fn set_query(&mut self, q: String, cx: &mut Context<Self>) {
        self.query = q;
        self.caret.update(cx, |c, cx| c.restart(cx));
        self.selected = 0;
        self.recent_sel = None;
        self.refresh();
        cx.notify();
    }

    pub fn select_tab(&mut self, tab: PickerTab, cx: &mut Context<Self>) {
        if self.tabs().contains(&tab) {
            self.tab = tab;
            self.selected = 0;
            self.recent_sel = None;
            self.refresh();
            cx.notify();
        }
    }

    /// The Standard tab's category.
    pub fn category(&self) -> PickerCategory {
        self.category
    }

    /// Opens the Standard tab on `category`.
    pub fn select_category(&mut self, category: PickerCategory, cx: &mut Context<Self>) {
        self.tab = PickerTab::Standard;
        self.category = category;
        self.selected = 0;
        self.recent_sel = None;
        self.refresh();
        self.scroll.scroll_to_item(0, gpui::ScrollStrategy::Top);
        cx.notify();
    }

    /// The skin tone after the current one, wrapping back to the default.
    pub fn next_skin_tone(&mut self, cx: &mut Context<Self>) {
        let next = match self.skin_tone {
            None => Some(1),
            Some(n) if n < 5 => Some(n + 1),
            Some(_) => None,
        };
        self.set_skin_tone(next, cx);
    }

    pub fn skin_tone(&self) -> Option<u8> {
        self.skin_tone
    }

    /// Skin tone 1..=5 (light to dark); `None` for the default yellow.
    pub fn set_skin_tone(&mut self, t: Option<u8>, cx: &mut Context<Self>) {
        self.skin_tone = t.filter(|n| (1..=5).contains(n));
        self.refresh();
        cx.notify();
    }

    /// Seeds the Recent row (the workspace's persisted list, newest first).
    pub fn set_recent(&mut self, list: Vec<EmojiRef>, cx: &mut Context<Self>) {
        let mut list = canonical_list(list);
        list.truncate(MAX_RECENT);
        self.recent = list;
        self.recent_sel = None;
        cx.notify();
    }

    /// The Recent row: the seeded list with this picker's picks in front, newest first.
    pub fn recent(&self) -> Vec<EmojiRef> {
        self.recent.clone()
    }

    /// Current grid contents: matches of the query in the active tab, best first.
    pub fn results(&self) -> Vec<EmojiRef> {
        self.cache.clone()
    }

    fn refresh(&mut self) {
        self.cache = self.compute_results();
        self.labels = self
            .cache
            .iter()
            .map(|e| SharedString::from(format!(":{}:", e.shortcode)))
            .collect();
    }

    /// Matching custom emoji, best score first, ties by shortcode (so an empty
    /// query lists every one alphabetically).
    fn custom_results(&self) -> Vec<(i32, EmojiRef)> {
        let mut v: Vec<(i32, EmojiRef)> = self
            .custom
            .iter()
            .filter_map(|c| {
                fuzzy_score(&self.query, &c.shortcode).map(|s| {
                    (
                        s,
                        EmojiRef {
                            shortcode: c.shortcode.clone(),
                            unicode: None,
                            skin_tone: None,
                        },
                    )
                })
            })
            .collect();
        v.sort_by(|a, b| {
            b.0.cmp(&a.0)
                .then_with(|| a.1.shortcode.cmp(&b.1.shortcode))
        });
        v
    }

    fn compute_results(&self) -> Vec<EmojiRef> {
        match self.tab {
            PickerTab::Custom => self.custom_results().into_iter().map(|(_, e)| e).collect(),
            PickerTab::Standard => {
                // Typing searches every category.
                let category = if self.query.is_empty() {
                    self.category
                } else {
                    PickerCategory::Recent
                };
                let mut v: Vec<(i32, &'static emojis::Emoji, &'static str)> = emojis::iter()
                    .filter(|e| e.skin_tone().is_none_or(|t| t == emojis::SkinTone::Default))
                    .filter(|e| category.holds(e.group()))
                    .filter_map(|e| {
                        e.shortcodes()
                            .filter_map(|s| fuzzy_score(&self.query, s).map(|n| (n, s)))
                            .max_by_key(|(n, _)| *n)
                            .map(|(n, s)| (n, e, s))
                    })
                    .collect();
                let mut rows: Vec<(i32, String, EmojiRef)> = v
                    .drain(..)
                    .map(|(s, e, code)| (s, code.to_string(), self.standard_ref(e, code)))
                    .collect();
                if self.query.is_empty() {
                    // One category lists all of it (the grid is virtualised);
                    // the opening view caps the whole set.
                    if category == PickerCategory::Recent {
                        rows.truncate(MAX_SHOWN);
                    }
                } else {
                    // The Emoji tab searches the workspace's custom emoji too.
                    if self.custom_enabled {
                        rows.extend(
                            self.custom_results()
                                .into_iter()
                                .map(|(s, e)| (s, e.shortcode.to_string(), e)),
                        );
                    }
                    rows.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
                    rows.truncate(MAX_SHOWN);
                }
                rows.into_iter().map(|(_, _, e)| e).collect()
            }
        }
    }

    fn standard_ref(&self, e: &'static emojis::Emoji, code: &str) -> EmojiRef {
        let toned = self
            .skin_tone
            .and_then(tone)
            .and_then(|t| e.with_skin_tone(t));
        EmojiRef {
            shortcode: code.into(),
            unicode: Some(toned.unwrap_or(e).as_str().into()),
            skin_tone: toned.and(self.skin_tone),
        }
    }

    /// Emits [`EmojiPicked`] for the selected cell and remembers it as recent.
    pub fn confirm(&mut self, cx: &mut Context<Self>) {
        let e = match self.recent_sel {
            Some(i) => self.recent.get(i).cloned(),
            None => self.cache.get(self.selected).cloned(),
        };
        let Some(e) = e else {
            return;
        };
        self.pick(e, cx);
    }

    /// The Recent row is drawn: no query, Standard tab on Recent, something recent.
    fn recent_shown(&self) -> bool {
        self.query.is_empty()
            && self.tab == PickerTab::Standard
            && self.category == PickerCategory::Recent
            && !self.recent.is_empty()
    }

    /// The emoji the keyboard selection is on, named in the preview footer.
    pub fn highlighted(&self) -> Option<&EmojiRef> {
        match self.recent_selected() {
            Some(i) => self.recent.get(i),
            None => self.cache.get(self.selected),
        }
    }

    /// Index of the keyboard selection inside the Recent row, if it is there.
    pub fn recent_selected(&self) -> Option<usize> {
        self.recent_sel.filter(|_| self.recent_shown())
    }

    fn pick(&mut self, e: EmojiRef, cx: &mut Context<Self>) {
        let e = canonical(e);
        self.recent.retain(|r| !same_emoji(r, &e));
        self.recent.insert(0, e.clone());
        self.recent.truncate(MAX_RECENT);
        cx.emit(EmojiPicked(e));
    }

    fn step(&mut self, delta: isize, cx: &mut Context<Self>) {
        let vertical = delta.unsigned_abs() == COLUMNS;
        if let Some(i) = self.recent_selected() {
            // In the Recent row: left and right walk it, down returns to the grid.
            if !vertical {
                let last = self.recent.len() - 1;
                self.recent_sel = Some((i as isize + delta).clamp(0, last as isize) as usize);
            } else if delta > 0 {
                self.recent_sel = None;
                self.selected = i.min(self.cache.len().saturating_sub(1));
            }
            cx.notify();
            return;
        }
        if vertical && delta < 0 && self.selected < COLUMNS && self.recent_shown() {
            // Up from the grid's first row enters the Recent row.
            self.recent_sel = Some(self.selected.min(self.recent.len() - 1));
            cx.notify();
            return;
        }
        let n = self.cache.len();
        if n == 0 {
            return;
        }
        self.selected = (self.selected as isize + delta).clamp(0, n as isize - 1) as usize;
        self.scroll
            .scroll_to_item(self.selected / COLUMNS, gpui::ScrollStrategy::Nearest);
        cx.notify();
    }

    fn on_key_down(&mut self, ev: &KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        self.caret.update(cx, |c, cx| c.restart(cx));
        let k = &ev.keystroke;
        let m = &k.modifiers;
        if m.control || m.platform || m.alt {
            return;
        }
        match k.key.as_str() {
            "backspace" => {
                let mut q = self.query.clone();
                q.pop();
                self.set_query(q, cx);
            }
            key => {
                let typed = match k.key_char.as_deref() {
                    Some(c) => c,
                    None if key.chars().count() == 1 => key,
                    None => return,
                };
                let q = format!("{}{typed}", self.query);
                self.set_query(q, cx);
            }
        }
    }

    /// One emoji as drawn: its custom image when the cache can fetch it, else
    /// the glyph (or `:shortcode:`).
    fn cell_content(&self, e: &EmojiRef, cx: &App) -> AnyElement {
        let image = if e.unicode.is_none() {
            self.images.get(&e.shortcode)
        } else {
            None
        };
        match (image, media::has_image_cache(cx)) {
            (Some(image), true) => media::emoji_hook(image, &e.shortcode),
            _ => glyph(e).into_any_element(),
        }
    }

    /// A row of [`COLUMNS`] grid cells; `uniform_list` draws only the visible ones.
    fn render_rows(
        &mut self,
        range: Range<usize>,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let colors = *cx.theme().colors();
        let recent_sel = self.recent_selected();
        let mut out = Vec::with_capacity(range.len());
        for row in range {
            let mut line = grid_line(div().id(("picker-row", row)));
            for col in 0..COLUMNS {
                let i = row * COLUMNS + col;
                let Some(e) = self.cache.get(i).cloned() else {
                    // Empty cells keep the columns of a short last row.
                    line = line.child(div().flex_1());
                    continue;
                };
                let tooltip = self
                    .labels
                    .get(i)
                    .cloned()
                    .unwrap_or_else(|| format!(":{}:", e.shortcode).into());
                let e2 = e.clone();
                let selected = i == self.selected && recent_sel.is_none();
                line = line.child(
                    grid_cell(div().id(("picker-cell", i)), selected, &colors)
                        .debug_selector(move || format!("picker-cell-{i}"))
                        .child(self.cell_content(&e, cx))
                        .tooltip(tooltip_shared(tooltip))
                        .on_click(cx.listener(move |this, _, _, cx| this.pick(e2.clone(), cx))),
                );
            }
            out.push(line.into_any_element());
        }
        out
    }
}

/// Height of one grid row: a cell and the gap under it.
fn row_height() -> gpui::Pixels {
    cell_height() + metrics::SPACE_1
}

/// Height of a cell: 34 px, taller when the theme's emoji size needs it.
fn cell_height() -> gpui::Pixels {
    metrics::text_rows(metrics::LAYOUT_EMOJI_CELL, &[metrics::font_size_2xl()])
}

/// A row of grid cells with the board's 2 px gaps.
fn grid_line(d: gpui::Stateful<gpui::Div>) -> gpui::Stateful<gpui::Div> {
    d.flex()
        .w_full()
        .h(row_height())
        .pb(metrics::SPACE_1)
        .gap(metrics::SPACE_1)
}

/// One emoji cell: [`cell_height`] tall, the selected one on the soft accent with an
/// inset accent ring (the board's `.em-grid span.on`).
fn grid_cell(
    d: gpui::Stateful<gpui::Div>,
    selected: bool,
    colors: &themes::ThemeColors,
) -> gpui::Stateful<gpui::Div> {
    let (soft, ring, hover) = (
        colors.accent_soft,
        colors.element_background,
        colors.element_hover,
    );
    d.flex_1()
        .min_w_0()
        .h(cell_height())
        .flex()
        .items_center()
        .justify_center()
        .rounded(metrics::RADIUS_CHROME)
        .overflow_hidden()
        .text_size(metrics::font_size_2xl())
        .cursor_pointer()
        .hover(move |d| d.bg(hover))
        .when(selected, |d| {
            d.bg(soft).shadow(vec![gpui::BoxShadow {
                color: ring,
                offset: gpui::point(gpui::px(0.0), gpui::px(0.0)),
                blur_radius: gpui::px(0.0),
                spread_radius: metrics::LAYOUT_CELL_RING,
                inset: true,
            }])
        })
}

impl Focusable for EmojiPicker {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for EmojiPicker {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // The active tab's tile, which slides to the tab picked next.
        let active_tab = match self.tab {
            PickerTab::Custom => Some(PickerCategory::ALL.len()),
            PickerTab::Standard => PickerCategory::ALL
                .into_iter()
                .position(|c| c == self.category),
        };
        let step = metrics::LAYOUT_ICON_TILE + metrics::SPACE_1;
        let (tab_x, sliding) = motion::glide(
            "picker-tab-glide",
            step * active_tab.unwrap_or(0) as f32,
            window,
            cx,
        );
        self.renders += 1;
        let theme = cx.theme().clone();
        let colors = *theme.colors();
        let tokens = themes::parla_tokens(&theme);
        let rows = self.cache.len().div_ceil(COLUMNS);
        let recent_sel = self.recent_selected();
        let recent = if self.recent_shown() {
            self.recent()
        } else {
            Vec::new()
        };
        // The Recent rows take their height from the grid, so the picker keeps one size.
        let grid_rows = GRID_ROWS
            .saturating_sub(recent.len().div_ceil(COLUMNS))
            .max(1);
        let grid_h = row_height() * rows.min(grid_rows) as f32;

        let live = !self.leaving;

        // Category icon tabs; Custom sits last when the workspace has custom emoji.
        let tab = |id: (&'static str, usize),
                   icon: IconName,
                   label: String,
                   active: bool|
         -> gpui::Stateful<gpui::Div> {
            let hover = colors.element_hover;
            div()
                .id(id)
                .when(live, |d| {
                    d.role(gpui::Role::Tab)
                        .aria_label(label.clone())
                        .aria_selected(active)
                        .tab_stop(true)
                        .focusable()
                })
                .flex()
                .flex_none()
                .items_center()
                .justify_center()
                .size(metrics::LAYOUT_ICON_TILE)
                .rounded(metrics::RADIUS_CHROME)
                .cursor_pointer()
                .focus_visible(crate::controls::focus_style(&colors))
                .when(active && !sliding, |d| d.bg(colors.accent_soft))
                .when(!active, |d| d.hover(move |d| d.bg(hover)))
                .tooltip(crate::reactions::tooltip_view(label))
                .child(
                    Icon::new(icon)
                        .size(metrics::ICON_SIZE_MD)
                        .color(if active {
                            tokens.accent_soft_text
                        } else {
                            tokens.text_subtle
                        }),
                )
        };
        let mut tabs = div()
            .id("picker-tabs")
            .debug_selector(|| "picker-tabs".into())
            .when(live, |d| d.role(gpui::Role::TabList))
            .flex()
            .flex_none()
            .gap(metrics::SPACE_1)
            .mt(metrics::SPACE_1)
            .pb(metrics::SPACE_4)
            .border_b_1()
            .border_color(tokens.border_subtle)
            .relative()
            .when(sliding && active_tab.is_some(), |d| {
                d.child(
                    div()
                        .debug_selector(|| "picker-tab-highlight".into())
                        .absolute()
                        .top_0()
                        .left(tab_x)
                        .size(metrics::LAYOUT_ICON_TILE)
                        .rounded(metrics::RADIUS_CHROME)
                        .bg(colors.accent_soft),
                )
            });
        for (i, c) in PickerCategory::ALL.into_iter().enumerate() {
            let active = self.tab == PickerTab::Standard && self.category == c;
            tabs = tabs.child(crate::controls::on_activate(
                tab(("picker-category", i), c.icon(), c.label(cx), active)
                    .debug_selector(move || format!("picker-category-{i}")),
                cx,
                move |this, _, cx| this.select_category(c, cx),
            ));
        }
        if self.custom_enabled {
            let active = self.tab == PickerTab::Custom;
            tabs = tabs.child(crate::controls::on_activate(
                tab(
                    ("picker-tab", 1),
                    IconName::Image,
                    t!(cx, "picker-tab-custom").into_owned(),
                    active,
                )
                .debug_selector(|| "picker-tab-custom".into()),
                cx,
                |this, _, cx| this.select_tab(PickerTab::Custom, cx),
            ));
        }

        // The search field: always the typing target, so it wears the focus border.
        let search = div()
            .debug_selector(|| "picker-search".into())
            .h(metrics::LAYOUT_INPUT_MIN)
            .flex_none()
            .flex()
            .items_center()
            .gap(metrics::SPACE_4)
            .px(metrics::SPACE_4)
            .rounded(metrics::RADIUS_MD)
            .border_2()
            .border_color(colors.border_focused)
            .bg(colors.surface_background)
            .text_size(metrics::font_size_sm())
            .child(
                Icon::new(IconName::Search)
                    .size(metrics::ICON_SIZE_BASE)
                    .color(tokens.text_subtle),
            )
            .when(!self.query.is_empty(), |d| d.child(self.query.clone()))
            .child(
                div()
                    .debug_selector(|| "picker-caret".into())
                    .flex_none()
                    .w(metrics::LAYOUT_CARET)
                    .h(metrics::SPACE_6)
                    .child(self.caret.clone()),
            )
            .when(self.query.is_empty(), |d| {
                d.child(
                    div()
                        .text_color(colors.text_muted)
                        .child(t!(cx, "picker-search").into_owned()),
                )
            });

        let grid = div()
            .id("picker-grid")
            .debug_selector(|| "picker-grid".into())
            .w_full()
            .child(
                uniform_list("picker-rows", rows, cx.processor(Self::render_rows))
                    .track_scroll(&self.scroll)
                    .w_full()
                    .h(grid_h),
            );
        let caps = |label: String, sel: &'static str| {
            div()
                .debug_selector(move || sel.into())
                .flex_none()
                .text_size(themes::metrics::font_size_2xs())
                .font_weight(themes::metrics::font_weight_semibold())
                .text_color(tokens.text_subtle)
                .child(label.to_uppercase())
        };

        // Preview footer: the highlighted emoji, its shortcode and name, and the
        // skin tone swatch (a click steps to the next tone).
        let shown = self.highlighted().cloned();
        let name = shown
            .as_ref()
            .and_then(|e| e.unicode.as_deref())
            .and_then(emojis::get)
            .map(|e| SharedString::new_static(e.name()));
        let shortcode = match self.recent_selected() {
            Some(_) => shown
                .as_ref()
                .map(|e| SharedString::from(format!(":{}:", e.shortcode))),
            None => self.labels.get(self.selected).cloned(),
        };
        let raised = colors.elevated_surface_background;
        let swatch_ring = colors.border_strong;
        let tone_label = t!(cx, "picker-skin-tone").into_owned();
        let footer = div()
            .debug_selector(|| "picker-preview".into())
            .flex()
            .flex_none()
            .items_center()
            .gap(metrics::SPACE_4)
            .mt(metrics::SPACE_1)
            .pt(metrics::SPACE_4)
            .border_t_1()
            .border_color(tokens.border_subtle)
            .child(
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .justify_center()
                    .size(metrics::LAYOUT_EMOJI_PREVIEW)
                    .text_size(metrics::LAYOUT_EMOJI_PREVIEW)
                    .when_some(shown.as_ref(), |d, e| d.child(self.cell_content(e, cx))),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_w_0()
                    .when_some(shortcode, |d, code| {
                        d.child(
                            div()
                                .truncate()
                                .text_size(metrics::font_size_sm())
                                .font_weight(metrics::font_weight_semibold())
                                .child(code),
                        )
                    })
                    .when_some(name, |d, name| {
                        d.child(
                            div()
                                .truncate()
                                .text_size(metrics::font_size_xs())
                                .text_color(tokens.text_subtle)
                                .child(name),
                        )
                    }),
            )
            .child(
                div()
                    .flex_none()
                    .text_size(metrics::font_size_xs())
                    .text_color(tokens.text_subtle)
                    .child(tone_label.clone()),
            )
            .child(crate::controls::on_activate(
                div()
                    .id("picker-tone")
                    .debug_selector(|| "picker-tone".into())
                    .when(live, |d| {
                        d.role(gpui::Role::Button)
                            .aria_label(t!(cx, "picker-skin-tone-next").into_owned())
                            .tab_stop(true)
                            .focusable()
                    })
                    .flex_none()
                    .size(metrics::LAYOUT_SKIN_SWATCH)
                    .rounded_full()
                    .cursor_pointer()
                    .bg(tone_swatch(self.skin_tone))
                    .shadow(vec![
                        gpui::BoxShadow {
                            color: raised,
                            offset: gpui::point(gpui::px(0.0), gpui::px(0.0)),
                            blur_radius: gpui::px(0.0),
                            spread_radius: metrics::SPACE_1,
                            inset: false,
                        },
                        gpui::BoxShadow {
                            color: swatch_ring,
                            offset: gpui::point(gpui::px(0.0), gpui::px(0.0)),
                            blur_radius: gpui::px(0.0),
                            spread_radius: metrics::SPACE_1 + gpui::px(1.0),
                            inset: false,
                        },
                    ])
                    .focus_visible(crate::controls::focus_style(&colors))
                    .tooltip(crate::reactions::tooltip_view(tone_label)),
                cx,
                |this, _, cx| this.next_skin_tone(cx),
            ));

        let mut root = div()
            .key_context(KEY_CONTEXT)
            .track_focus(&self.focus)
            .on_action(cx.listener(|this, _: &Confirm, _, cx| this.confirm(cx)))
            .on_action(cx.listener(|this, _: &SelectNext, _, cx| this.step(COLUMNS as isize, cx)))
            .on_action(
                cx.listener(|this, _: &SelectPrev, _, cx| this.step(-(COLUMNS as isize), cx)),
            )
            .on_action(cx.listener(|this, _: &SelectLeft, _, cx| this.step(-1, cx)))
            .on_action(cx.listener(|this, _: &SelectRight, _, cx| this.step(1, cx)))
            .on_action(cx.listener(|_, _: &Dismiss, _, cx| cx.emit(PickerDismissed)))
            .on_key_down(cx.listener(Self::on_key_down))
            .debug_selector(|| "picker".into())
            .flex()
            .flex_col()
            .gap(metrics::SPACE_3)
            .w(metrics::LAYOUT_EMOJI_PICKER)
            .p(metrics::SPACE_5)
            // Capped: the grid scrolls, the search, tabs and preview stay in view.
            .max_h(metrics::LAYOUT_POPOVER_MAX_HEIGHT)
            .overflow_hidden()
            .rounded(metrics::RADIUS_LG)
            .border_1()
            .border_color(colors.border)
            .bg(colors.elevated_surface_background)
            .shadow_lg()
            .text_color(colors.text)
            .child(search)
            .child(tabs);
        if !recent.is_empty() {
            let mut rows = div().flex().flex_col().flex_none();
            for (r, chunk) in recent.chunks(COLUMNS).enumerate() {
                let mut line = grid_line(div().id(("picker-recent-row", r)));
                for (c, e) in chunk.iter().enumerate() {
                    let i = r * COLUMNS + c;
                    let e2 = e.clone();
                    line = line.child(
                        grid_cell(
                            div().id(("picker-recent", i)),
                            recent_sel == Some(i),
                            &colors,
                        )
                        .debug_selector(move || format!("picker-recent-{i}"))
                        .child(self.cell_content(e, cx))
                        .tooltip(tooltip_shared(format!(":{}:", e.shortcode).into()))
                        .on_click(cx.listener(move |this, _, _, cx| this.pick(e2.clone(), cx))),
                    );
                }
                for _ in chunk.len()..COLUMNS {
                    line = line.child(div().flex_1());
                }
                rows = rows.child(line);
            }
            root = root
                .child(caps(
                    t!(cx, "picker-frequent").into_owned(),
                    "picker-frequent",
                ))
                .child(rows);
        }
        root.child(caps(
            t!(cx, "picker-results").into_owned(),
            "picker-results",
        ))
        .child(grid)
        .child(footer)
    }
}
