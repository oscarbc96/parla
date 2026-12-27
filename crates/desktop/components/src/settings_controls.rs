//! Controls of the Settings window (the SettingsGeneral, SettingsAppearance
//! and SettingsNotifications boards): switch, segmented control, choice card,
//! radio card, theme and density cards, chip, keyword field, time field,
//! select, notice, and the section and row layout. Presentation only: the page wires activation with
//! [`crate::controls::on_activate_app`]. Every control is a keyboard tab stop
//! with the focus ring and carries a `debug_selector` equal to its id.

use std::cell::Cell;
use std::rc::Rc;

use gpui::{
    AnyElement, App, Bounds, Context, Div, Entity, FocusHandle, Focusable as _,
    InteractiveElement as _, IntoElement, KeyDownEvent, MouseButton, MouseDownEvent,
    ParentElement as _, Pixels, Render, SharedString, Stateful, StatefulInteractiveElement as _,
    Styled as _, Window, div, prelude::*, relative,
};
use themes::FontSize;
use themes::{ActiveTheme as _, ThemeColors, metrics};

use crate::a11y::Named as _;
use crate::controls::focus_style;
use crate::text_input::TextInput;
use crate::truncate::Ellipsize as _;

/// A bare control frame for a caller to style and wire: a tab stop with the
/// focus ring and a `debug_selector` equal to its id.
pub fn focus_target(id: impl Into<SharedString>, colors: &ThemeColors) -> Stateful<Div> {
    focusable(&id.into(), colors)
}

/// [`focusable`] for a control that may be disabled: a disabled one keeps its
/// id and `debug_selector` but is no tab stop and shows no pointer.
fn focusable_if(id: &SharedString, enabled: bool, colors: &ThemeColors) -> Stateful<Div> {
    if enabled {
        return focusable(id, colors);
    }
    let selector = id.to_string();
    div()
        .id(id.clone())
        .debug_selector(move || selector.clone())
}

/// A control frame that takes the keyboard focus and shows the ring.
fn focusable(id: &SharedString, colors: &ThemeColors) -> Stateful<Div> {
    let selector = id.to_string();
    div()
        .id(id.clone())
        .debug_selector(move || selector.clone())
        .cursor_pointer()
        .tab_stop(true)
        .focusable()
        .focus_visible(focus_style(colors))
}

/// An on/off switch: a 34 by 20 track, accent when on, with a `thumb`
/// coloured thumb (`switch.thumb`, white in the built-in themes) and a small
/// shadow.
pub fn switch(
    id: impl Into<SharedString>,
    on: bool,
    colors: &ThemeColors,
    thumb: gpui::Hsla,
) -> Stateful<Div> {
    let id = id.into();
    let thumb = Thumb {
        id: id.clone(),
        on,
        colour: thumb,
    };
    focusable(&id, colors)
        .flex()
        .flex_none()
        .items_center()
        .px(metrics::SPACE_1)
        .w(metrics::LAYOUT_SWITCH_WIDTH)
        .h(metrics::SPACE_7)
        .rounded(metrics::RADIUS_FULL)
        .bg(if on {
            colors.element_background
        } else {
            colors.border_strong
        })
        .child(thumb)
}

/// The thumb of a [`switch`], sliding to the end it is at.
#[derive(IntoElement)]
struct Thumb {
    id: SharedString,
    on: bool,
    colour: gpui::Hsla,
}

impl RenderOnce for Thumb {
    fn render(self, window: &mut Window, cx: &mut gpui::App) -> impl IntoElement {
        #[cfg(any(test, feature = "test-support"))]
        let selector = format!("{}-thumb", self.id);
        let id = gpui::ElementId::NamedChild(
            std::sync::Arc::new(gpui::ElementId::Name(self.id)),
            "thumb".into(),
        );
        let travel = metrics::LAYOUT_SWITCH_WIDTH - metrics::SPACE_6 - metrics::SPACE_1 * 2.0;
        let thumb = div()
            .flex_none()
            .size(metrics::SPACE_6)
            .ml(travel * crate::motion::toggled(id, self.on, window, cx))
            .rounded(metrics::RADIUS_FULL)
            .shadow_sm()
            .bg(self.colour);
        #[cfg(any(test, feature = "test-support"))]
        let thumb = thumb.debug_selector(move || selector);
        thumb
    }
}

/// A [`switch`] that cannot be turned on here: off, its track and thumb
/// faded towards the background, out of the tab order and described as
/// unavailable. Nothing is wired to it; the row says why.
pub fn switch_unavailable(
    id: impl Into<SharedString>,
    colors: &ThemeColors,
    thumb: gpui::Hsla,
    l: &i18n::Localizer,
) -> Stateful<Div> {
    let mut faded = *colors;
    faded.border_strong = themes::color::faded(colors.border_strong, colors.background, DISABLED);
    let thumb = themes::color::faded(thumb, colors.background, DISABLED);
    disabled(switch(id, false, &faded, thumb), l)
}

/// The sunken frame around the segments of a segmented control.
pub fn segmented(segments: impl IntoIterator<Item = Stateful<Div>>, colors: &ThemeColors) -> Div {
    div()
        .flex()
        .flex_none()
        .gap(metrics::SPACE_1)
        .p(metrics::LAYOUT_SEGMENT_PAD)
        .rounded(metrics::RADIUS_FLOATING)
        .border_1()
        .border_color(colors.border)
        .bg(colors.panel_background)
        .children(segments)
}

/// [`segmented`] as a labelled radio group, for screen readers: `label`
/// names the choice (the row's label).
pub fn segmented_group(
    id: impl Into<SharedString>,
    label: impl Into<SharedString>,
    segments: impl IntoIterator<Item = Stateful<Div>>,
    colors: &ThemeColors,
) -> Stateful<Div> {
    segmented(segments, colors)
        .id(id.into())
        .role(gpui::Role::RadioGroup)
        .aria_label(label)
}

/// One segment; the selected one is raised on the surface colour.
pub fn segment(
    id: impl Into<SharedString>,
    label: impl Into<SharedString>,
    selected: bool,
    colors: &ThemeColors,
) -> Stateful<Div> {
    segment_enabled(id, label, selected, true, colors)
}

/// A [`segment`] that may be disabled: dimmed, no tab stop, no pointer. The
/// caller wires nothing on it and says "unavailable" in its accessible name.
pub fn segment_enabled(
    id: impl Into<SharedString>,
    label: impl Into<SharedString>,
    selected: bool,
    enabled: bool,
    colors: &ThemeColors,
) -> Stateful<Div> {
    segment_frame(id, selected, enabled, colors).child(label.into())
}

/// A [`segment`] with an icon before its label (the Calls page's Join with,
/// the theme mode's monitor, sun and moon).
pub fn segment_icon(
    id: impl Into<SharedString>,
    icon: crate::icon::IconName,
    label: impl Into<SharedString>,
    selected: bool,
    colors: &ThemeColors,
) -> Stateful<Div> {
    let color = if selected {
        colors.text
    } else {
        colors.text_muted
    };
    segment_frame(id, selected, true, colors)
        .gap(metrics::SPACE_3)
        .child(
            crate::icon::Icon::new(icon)
                .size(metrics::ICON_SIZE_SM)
                .color(color),
        )
        .child(label.into())
}

/// A [`segment`] whose label holds key symbols (drawn as icons, spoken by name).
pub fn segment_keys(
    id: impl Into<SharedString>,
    label: &crate::keycap::Glyphs,
    selected: bool,
    colors: &ThemeColors,
) -> Stateful<Div> {
    let color = if selected {
        colors.text
    } else {
        colors.text_muted
    };
    segment_frame(id, selected, true, colors).child(label.row(metrics::ICON_SIZE_SM, color))
}

fn segment_frame(
    id: impl Into<SharedString>,
    selected: bool,
    enabled: bool,
    colors: &ThemeColors,
) -> Stateful<Div> {
    let id = id.into();
    let text = if selected {
        colors.text
    } else {
        colors.text_muted
    };
    focusable_if(&id, enabled, colors)
        .flex()
        .items_center()
        .h(metrics::text_rows(
            metrics::LAYOUT_ROW_COMPACT,
            &[metrics::font_size_xs()],
        ))
        .px(metrics::SPACE_5)
        .rounded(metrics::RADIUS_SM)
        .text_size(metrics::font_size_xs())
        .font_weight(metrics::font_weight_medium())
        .text_color(if enabled {
            text
        } else {
            crate::controls::dimmed(text)
        })
        .when(selected, |d| {
            d.bg(if enabled {
                colors.surface_background
            } else {
                crate::controls::dimmed(colors.surface_background)
            })
            .when(enabled, |d| d.shadow_sm())
        })
        .when(!selected && enabled, |d| {
            d.hover(|h| h.bg(colors.element_hover))
        })
        .role(gpui::Role::RadioButton)
        .aria_selected(selected)
}

/// A pill that picks one value (the language shortcuts).
pub fn chip(
    id: impl Into<SharedString>,
    label: impl Into<SharedString>,
    on: bool,
    colors: &ThemeColors,
    accent_text: gpui::Hsla,
) -> Stateful<Div> {
    let id = id.into();
    focusable(&id, colors)
        .flex()
        .items_center()
        .h(metrics::ruled_rows(
            metrics::LAYOUT_ROW_COMPACT,
            &[metrics::font_size_xs()],
            2,
        ))
        .px(metrics::SPACE_5)
        .rounded(metrics::RADIUS_FULL)
        .border_1()
        .text_size(metrics::font_size_xs())
        .font_weight(metrics::font_weight_medium())
        .when(on, |d| {
            d.bg(colors.accent_soft)
                .text_color(accent_text)
                .border_color(gpui::transparent_black())
        })
        .when(!on, |d| {
            d.bg(colors.panel_background)
                .text_color(colors.text_muted)
                .border_color(colors.border)
        })
        .child(label.into())
}

/// A square weekday tile with a one-letter label. `name` is the full day
/// name for assistive tech, so the letters (T, S) are not ambiguous; `on`
/// is exposed as the toggled state.
pub fn day_tile(
    id: impl Into<SharedString>,
    letter: impl Into<SharedString>,
    name: impl Into<SharedString>,
    on: bool,
    colors: &ThemeColors,
) -> Stateful<Div> {
    let id = id.into();
    let name: SharedString = name.into();
    focusable(&id, colors)
        .role(gpui::Role::Button)
        .aria_label(name.clone())
        .aria_toggled(if on {
            gpui::Toggled::True
        } else {
            gpui::Toggled::False
        })
        .tooltip(crate::reactions::tooltip_shared(name))
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .size(metrics::LAYOUT_DAY_TILE)
        .rounded(metrics::RADIUS_MD)
        .border_1()
        .text_size(metrics::font_size_xs())
        .font_weight(metrics::font_weight_semibold())
        .when(on, |d| {
            d.bg(colors.element_background)
                .text_color(colors.text_on_accent)
                .border_color(gpui::transparent_black())
        })
        .when(!on, |d| {
            d.bg(colors.surface_background)
                .text_color(colors.text_muted)
                .border_color(colors.border)
        })
        .child(letter.into())
}

/// A selectable card with a title and a one-line description; the selected
/// one has the accent ring.
pub fn choice_card(
    id: impl Into<SharedString>,
    title: impl Into<SharedString>,
    description: impl Into<SharedString>,
    selected: bool,
    colors: &ThemeColors,
    muted: gpui::Hsla,
) -> Stateful<Div> {
    choice_card_with_art(id, title, description, None, selected, colors, muted)
}

/// [`choice_card`] with a piece of art above its title (the Dock cards'
/// menu-bar strip).
pub fn choice_card_with_art(
    id: impl Into<SharedString>,
    title: impl Into<SharedString>,
    description: impl Into<SharedString>,
    art: Option<gpui::AnyElement>,
    selected: bool,
    colors: &ThemeColors,
    muted: gpui::Hsla,
) -> Stateful<Div> {
    let id = id.into();
    focusable(&id, colors)
        .flex()
        .flex_col()
        .flex_1()
        .gap(metrics::SPACE_4)
        .p(metrics::SPACE_5)
        .rounded(metrics::RADIUS_LG)
        .border_1()
        .border_color(if selected {
            colors.element_background
        } else {
            colors.border
        })
        .bg(colors.surface_background)
        .when(selected, |d| {
            d.shadow(vec![gpui::BoxShadow {
                color: colors.element_background,
                offset: gpui::point(gpui::px(0.0), gpui::px(0.0)),
                blur_radius: gpui::px(0.0),
                spread_radius: metrics::SPACE_1,
                inset: false,
            }])
        })
        .text_size(metrics::font_size_sm())
        .font_weight(metrics::font_weight_semibold())
        .text_color(colors.text)
        .children(art)
        .child(title.into())
        .child(
            div()
                .text_size(metrics::font_size_xs())
                .font_weight(metrics::font_weight_regular())
                .text_color(muted)
                .child(description.into()),
        )
}

/// The closed select: the current value and a chevron. `open` shows the ring
/// of the border while its list is shown.
pub fn select_trigger(
    id: impl Into<SharedString>,
    value: impl Into<SharedString>,
    open: bool,
    colors: &ThemeColors,
) -> Stateful<Div> {
    select_trigger_with(id, None, value, open, colors)
}

/// A [`select_trigger`] that may be disabled: half-strength colours, no tab
/// stop, no pointer, the same size. The caller wires nothing on it and says
/// "unavailable" in its accessible name.
pub fn select_trigger_enabled(
    id: impl Into<SharedString>,
    value: impl Into<SharedString>,
    open: bool,
    enabled: bool,
    colors: &ThemeColors,
) -> Stateful<Div> {
    select_trigger_inner(id.into(), None, value.into(), open, enabled, colors)
}

/// [`select_trigger`] with an icon before the value (the onboarding language).
pub fn select_trigger_with(
    id: impl Into<SharedString>,
    icon: Option<crate::icon::IconName>,
    value: impl Into<SharedString>,
    open: bool,
    colors: &ThemeColors,
) -> Stateful<Div> {
    select_trigger_inner(id.into(), icon, value.into(), open, true, colors)
}

fn select_trigger_inner(
    id: SharedString,
    icon: Option<crate::icon::IconName>,
    value: SharedString,
    open: bool,
    enabled: bool,
    colors: &ThemeColors,
) -> Stateful<Div> {
    let label = div()
        .flex()
        .items_center()
        .gap(metrics::SPACE_3)
        .children(icon.map(|i| {
            crate::icon::Icon::new(i)
                .size(metrics::ICON_SIZE_SM)
                .color(colors.text_muted)
        }))
        .child(value);
    let dim = |c: gpui::Hsla| {
        if enabled {
            c
        } else {
            crate::controls::dimmed(c)
        }
    };
    focusable_if(&id, enabled, colors)
        .flex()
        .items_center()
        .justify_between()
        .gap(metrics::SPACE_4)
        .h(metrics::LAYOUT_ROW_COZY)
        .min_w(metrics::LAYOUT_FIELD_MD)
        .px(metrics::SPACE_5)
        .rounded(metrics::RADIUS_MD)
        .border_1()
        .border_color(dim(if open {
            colors.border_focused
        } else {
            colors.border_strong
        }))
        .bg(dim(colors.surface_background))
        .text_size(metrics::font_size_sm())
        .text_color(dim(colors.text))
        .child(label)
        .child(
            crate::icon::Icon::new(crate::icon::IconName::ChevDown)
                .size(metrics::ICON_SIZE_SM)
                .color(dim(colors.text_muted)),
        )
}

/// The closed select of a table cell (the board's `.pill`): the value in
/// small muted text and a chevron, 24 pt tall. `open` rings the border.
pub fn pill_trigger(
    id: impl Into<SharedString>,
    value: impl Into<SharedString>,
    open: bool,
    colors: &ThemeColors,
) -> Stateful<Div> {
    let id = id.into();
    focusable(&id, colors)
        .flex()
        .flex_none()
        .items_center()
        .gap(metrics::SPACE_2)
        .h(themes::metrics::ruled_rows(
            PILL_HEIGHT,
            &[themes::metrics::font_size_xs()],
            2,
        ))
        .px(metrics::SPACE_4)
        .rounded(metrics::RADIUS_SM)
        .border_1()
        .border_color(if open {
            colors.border_focused
        } else {
            colors.border
        })
        .bg(colors.surface_background)
        .text_size(metrics::font_size_xs())
        .text_color(colors.text_muted)
        .child(value.into())
        .child(
            crate::icon::Icon::new(crate::icon::IconName::ChevDown)
                .size(metrics::font_size_xs())
                .color(colors.text_muted),
        )
}

/// The closed button of a filter menu under a page title or search field
/// (Files filters, Search sort): `text` and a chevron, 30 pt tall, at most
/// [`metrics::LAYOUT_FILTER_BUTTON_MAX`] wide (a longer label is cut with an
/// ellipsis; `aria` keeps the full text). A keyboard tab stop with the focus
/// ring; `open` rings the border and sets the expanded state.
pub fn filter_trigger(
    id: impl Into<SharedString>,
    text: impl Into<SharedString>,
    aria: impl Into<SharedString>,
    open: bool,
    colors: &ThemeColors,
) -> Stateful<Div> {
    let id = id.into();
    let hover = colors.element_hover;
    focusable(&id, colors)
        .role(gpui::Role::Button)
        .aria_label(aria.into())
        .aria_expanded(open)
        .flex()
        .items_center()
        .gap(metrics::SPACE_3)
        .h(metrics::ruled_rows(
            metrics::LAYOUT_FILTER_BUTTON,
            &[metrics::font_size_sm()],
            2,
        ))
        .max_w(metrics::LAYOUT_FILTER_BUTTON_MAX)
        .overflow_hidden()
        .px(metrics::SPACE_5)
        .rounded(metrics::RADIUS_MD)
        .border_1()
        .border_color(if open {
            colors.border_focused
        } else {
            colors.border_strong
        })
        .bg(colors.surface_background)
        .text_color(colors.text_muted)
        .text_size(metrics::font_size_sm())
        .font_weight(metrics::font_weight_medium())
        .hover(move |d| d.bg(hover))
        .child(
            div()
                .min_w_0()
                .overflow_hidden()
                .whitespace_nowrap()
                .text_ellipsis()
                .child(text.into()),
        )
        .child(
            div().flex_none().child(
                crate::icon::Icon::new(crate::icon::IconName::ChevDown)
                    .size(metrics::ICON_SIZE_SM)
                    .color(colors.text_muted),
            ),
        )
}

/// Height of a [`pill_trigger`].
pub const PILL_HEIGHT: Pixels = metrics::SPACE_8;

/// Bar height of a waveform level (`0..=6`): `SPACE_1` for level 0 up to
/// `SPACE_7` for level 6; a higher level is clamped.
pub fn wave_height(level: u8) -> Pixels {
    match level {
        0 => metrics::SPACE_1,
        1 => metrics::SPACE_2,
        2 => metrics::SPACE_3,
        3 => metrics::SPACE_4,
        4 => metrics::SPACE_5,
        5 => metrics::SPACE_6,
        _ => metrics::SPACE_7,
    }
}

/// A sound tile (the board's `.snd`): the sound's name and a waveform, which
/// pick it, and an optional `play` button that previews it; a tile without
/// one (None) has no waveform either. `wave` is the sound's own bar levels
/// (`0..=6`, see [`wave_height`]). The picked tile has the accent ring.
/// `select` carries the id; `play` is the caller's.
pub fn sound_tile(
    select: Stateful<Div>,
    name: impl Into<SharedString>,
    selected: bool,
    play: Option<Stateful<Div>>,
    wave: &[u8],
    colors: &ThemeColors,
) -> Div {
    let audible = play.is_some();
    let wave = div()
        .flex()
        .flex_1()
        .min_w_0()
        .items_center()
        .gap(metrics::SPACE_1)
        .overflow_hidden()
        .children(wave.iter().filter(|_| audible).map(|level| {
            div()
                .flex_none()
                .w(metrics::SPACE_1)
                .h(wave_height(*level))
                .rounded(metrics::SPACE_1)
                .bg(colors.border_strong)
        }));
    div()
        .flex()
        .flex_1()
        .min_w_0()
        .items_center()
        .gap(metrics::SPACE_4)
        .h(small_text_row(metrics::LAYOUT_SETTING_ROW))
        .pr(metrics::SPACE_3)
        .rounded(metrics::RADIUS_FLOATING)
        .border_1()
        .border_color(if selected {
            colors.element_background
        } else {
            colors.border
        })
        .bg(colors.surface_background)
        .when(selected, |d| {
            // The radio cards' 1 px accent ring outside the border.
            d.shadow(vec![gpui::BoxShadow {
                color: colors.element_background,
                offset: gpui::point(gpui::px(0.0), gpui::px(0.0)),
                blur_radius: gpui::px(0.0),
                spread_radius: gpui::px(1.0),
                inset: false,
            }])
        })
        .child(
            select
                .flex()
                .flex_1()
                .min_w_0()
                .h_full()
                .items_center()
                .gap(metrics::SPACE_4)
                .pl(metrics::SPACE_5)
                .rounded(metrics::RADIUS_FLOATING)
                .text_size(metrics::font_size_sm())
                .font_weight(metrics::font_weight_semibold())
                .text_color(colors.text)
                // A sound's name keeps a fixed column so the waveforms line
                // up; the silent tile has no waveform, so its longer label
                // takes the whole row. Both stay on one line and truncate
                // rather than spill out of the tile.
                .child(
                    div()
                        .when(audible, |d| {
                            d.flex_none().w(metrics::LAYOUT_SETTINGS_SOUND_NAME)
                        })
                        .when(!audible, |d| d.flex_1().min_w_0())
                        .truncate()
                        .child(name.into()),
                )
                .when(audible, |d| d.child(wave)),
        )
        .children(play)
}

/// A sound tile's play button: a round accent-soft button with the volume
/// glyph. `label` names it ("Play Subtle").
pub fn play_button(
    id: impl Into<SharedString>,
    label: impl Into<SharedString>,
    colors: &ThemeColors,
    soft_text: gpui::Hsla,
) -> Stateful<Div> {
    let id = id.into();
    focusable(&id, colors)
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .size(metrics::LAYOUT_TITLEBAR_BUTTON)
        .rounded(metrics::RADIUS_FULL)
        .bg(colors.accent_soft)
        .role(gpui::Role::Button)
        .aria_label(label.into())
        .child(
            crate::icon::Icon::new(crate::icon::IconName::Volume)
                .size(metrics::ICON_SIZE_SM)
                .color(soft_text),
        )
}

/// A row of `font.size.sm` text, at least `least` tall.
fn small_text_row(least: Pixels) -> Pixels {
    metrics::text_rows(least, &[metrics::font_size_sm()])
}

/// One row of an open select list; the current one carries a check mark.
pub fn select_option(
    id: impl Into<SharedString>,
    label: impl Into<SharedString>,
    selected: bool,
    colors: &ThemeColors,
) -> Stateful<Div> {
    let id = id.into();
    focusable(&id, colors)
        .flex()
        .items_center()
        .justify_between()
        .h(small_text_row(metrics::LAYOUT_MENU_ROW))
        .px(metrics::SPACE_5)
        .rounded(metrics::RADIUS_SM)
        .text_size(metrics::font_size_sm())
        .text_color(colors.text)
        .hover(|h| h.bg(colors.element_hover))
        .when(selected, |d| d.bg(colors.element_selected))
        .child(label.into())
        .children(selected.then(|| {
            crate::icon::Icon::new(crate::icon::IconName::Check)
                .size(metrics::ICON_SIZE_SM)
                .color(colors.text)
        }))
}

/// The list of an open select: a raised popover with the theme's border and
/// shadow.
pub fn select_list(options: impl IntoIterator<Item = Stateful<Div>>, colors: &ThemeColors) -> Div {
    div()
        .flex()
        .flex_col()
        .p(metrics::SPACE_2)
        .min_w(metrics::LAYOUT_FIELD_MD)
        .max_h(metrics::LAYOUT_POPOVER_MAX_HEIGHT)
        .rounded(metrics::RADIUS_MD)
        .border_1()
        .border_color(colors.border)
        .bg(colors.elevated_surface_background)
        .shadow_md()
        // Presses on the list stop here, not on the rows it covers.
        .occlude()
        .children(options)
}

/// What a select keeps between frames: focus handles for its trigger and
/// options, and where the trigger was last drawn.
struct SelectState {
    trigger: FocusHandle,
    options: Vec<FocusHandle>,
    trigger_bounds: Rc<Cell<Bounds<Pixels>>>,
}

/// A pick run from a key press (Enter in a select's search field).
pub type PickFn = Rc<dyn Fn(&mut Window, &mut App)>;

/// The search field on top of a select's list (see [`searchable_select`]).
struct SelectSearch {
    input: Entity<TextInput>,
    /// Shown under the rows (a calendar), with the handle around it: Tab
    /// past the last row walks into it.
    footer: Option<(FocusHandle, AnyElement)>,
    /// Enter in the field: picks the first visible match, `None` when there is
    /// none.
    first: Option<PickFn>,
    /// The muted "No matches" row, shown while the list has no row.
    empty: SharedString,
    border: gpui::Hsla,
    /// The field has the keyboard focus: it draws the focus ring.
    focused: bool,
}

/// A select: `trigger` (from [`select_trigger`]) and, while `options` is
/// given, its list floating over the page. The list hangs under the
/// trigger, right-aligned with it, or sits above it when the window has no
/// room below; it never moves the rows around it. A press outside the list
/// and the trigger, or Escape, calls `on_dismiss`; the caller closes it after
/// a pick. Down and Tab walk into and through the options, Up and Shift-Tab
/// back to the trigger, and the focus returns to the trigger on close.
/// The list carries the debug selector `<id>-list`.
pub fn select(
    id: impl Into<SharedString>,
    trigger: Stateful<Div>,
    options: Option<Vec<Stateful<Div>>>,
    colors: &ThemeColors,
    on_dismiss: impl Fn(&mut Window, &mut App) + 'static,
    window: &mut Window,
    cx: &mut App,
) -> Div {
    select_below(
        id,
        trigger,
        metrics::LAYOUT_ROW_COZY,
        options,
        colors,
        on_dismiss,
        window,
        cx,
    )
}

/// [`select`] for a trigger `height` tall (a [`pill_trigger`]): the list
/// hangs right under it.
#[allow(clippy::too_many_arguments)]
pub fn select_below(
    id: impl Into<SharedString>,
    trigger: Stateful<Div>,
    height: Pixels,
    options: Option<Vec<Stateful<Div>>>,
    colors: &ThemeColors,
    on_dismiss: impl Fn(&mut Window, &mut App) + 'static,
    window: &mut Window,
    cx: &mut App,
) -> Div {
    select_core(
        id, trigger, height, options, None, colors, on_dismiss, window, cx,
    )
}

#[allow(clippy::too_many_arguments)]
fn select_core(
    id: impl Into<SharedString>,
    trigger: Stateful<Div>,
    height: Pixels,
    options: Option<Vec<Stateful<Div>>>,
    search: Option<SelectSearch>,
    colors: &ThemeColors,
    on_dismiss: impl Fn(&mut Window, &mut App) + 'static,
    window: &mut Window,
    cx: &mut App,
) -> Div {
    let id = id.into();
    let state = window.use_keyed_state(SharedString::from(format!("{id}-select")), cx, |_, cx| {
        SelectState {
            trigger: cx.focus_handle().tab_stop(true),
            options: Vec::new(),
            trigger_bounds: Rc::default(),
        }
    });
    let n = options.as_ref().map_or(0, Vec::len);
    state.update(cx, |s, cx| {
        while s.options.len() < n {
            s.options.push(cx.focus_handle());
        }
    });
    let (trigger_focus, focus, bounds) = {
        let s = state.read(cx);
        (
            s.trigger.clone(),
            s.options[..n].to_vec(),
            s.trigger_bounds.clone(),
        )
    };
    let record = bounds.clone();
    let root = div()
        .relative()
        .flex_none()
        .child(trigger.track_focus(&trigger_focus))
        // Where the trigger is, so a press on it toggles the list instead of
        // closing and reopening it.
        .child(
            gpui::canvas(move |b, _, _| record.set(b), |_, _, _, _| {})
                .absolute()
                .top_0()
                .left_0()
                .size_full(),
        );
    let Some(options) = options else {
        return root;
    };
    let on_dismiss = Rc::new(on_dismiss);
    let field_focus = search.as_ref().map(|s| s.input.focus_handle(cx));
    let first = search.as_ref().and_then(|s| s.first.clone());
    let footer_focus = search
        .as_ref()
        .and_then(|s| s.footer.as_ref())
        .map(|f| f.0.clone());
    let keys = {
        let footer_focus = footer_focus.clone();
        let (trigger_focus, focus, on_dismiss, field_focus, first) = (
            trigger_focus.clone(),
            focus.clone(),
            on_dismiss.clone(),
            field_focus.clone(),
            first.clone(),
        );
        move |ev: &KeyDownEvent, window: &mut Window, cx: &mut App| {
            let k = &ev.keystroke;
            let tab = k.key == "tab";
            let forward = k.key == "down" || (tab && !k.modifiers.shift);
            let back = k.key == "up" || (tab && k.modifiers.shift);
            if let Some(footer) = footer_focus
                .as_ref()
                .filter(|f| f.contains_focused(window, cx))
            {
                if k.key == "escape" {
                    on_dismiss(window, cx);
                    window.focus(&trigger_focus, cx);
                } else if tab {
                    if back {
                        window.focus_prev(cx);
                    } else {
                        window.focus_next(cx);
                    }
                    if !footer.contains_focused(window, cx) {
                        on_dismiss(window, cx);
                        window.focus(&trigger_focus, cx);
                    }
                } else if !(forward || back) {
                    return;
                }
                cx.stop_propagation();
                return;
            }
            // Tab past the last row goes on into the footer.
            let into_footer = |window: &mut Window, cx: &mut App| {
                footer_focus.as_ref().filter(|_| tab && forward).map(|f| {
                    window.focus(f, cx);
                    window.focus_next(cx);
                })
            };
            if field_focus.as_ref().is_some_and(|f| f.is_focused(window)) {
                // In the search field: Escape closes, Down and Tab walk into
                // the options, Enter picks the first match; the rest types.
                if k.key == "escape" {
                    on_dismiss(window, cx);
                    window.focus(&trigger_focus, cx);
                } else if forward {
                    match focus.first() {
                        Some(f) => window.focus(f, cx),
                        None if tab => {
                            let entered = into_footer(window, cx).is_some();
                            if !entered {
                                on_dismiss(window, cx);
                                window.focus(&trigger_focus, cx);
                                return;
                            }
                        }
                        None => {}
                    }
                } else if tab && back {
                    window.focus(&trigger_focus, cx);
                } else if k.key == "enter" {
                    if let Some(first) = &first {
                        first(window, cx);
                    }
                } else {
                    return;
                }
                cx.stop_propagation();
                return;
            }
            let at = if trigger_focus.is_focused(window) {
                None
            } else if let Some(i) = focus.iter().position(|f| f.is_focused(window)) {
                Some(i)
            } else {
                return;
            };
            if k.key == "escape" {
                on_dismiss(window, cx);
                window.focus(&trigger_focus, cx);
            } else if forward {
                let next = at.map_or(0, |i| i + 1);
                match (at, &field_focus) {
                    // From the trigger the search field comes first.
                    (None, Some(field)) => window.focus(field, cx),
                    _ => match focus.get(next) {
                        Some(f) => window.focus(f, cx),
                        None if tab => {
                            // Past the last option: into the footer, else
                            // close and let Tab move on.
                            let entered = into_footer(window, cx).is_some();
                            if !entered {
                                on_dismiss(window, cx);
                                window.focus(&trigger_focus, cx);
                                return;
                            }
                        }
                        None => {}
                    },
                }
            } else if back {
                match at {
                    Some(0) => window.focus(field_focus.as_ref().unwrap_or(&trigger_focus), cx),
                    Some(i) => window.focus(&focus[i - 1], cx),
                    None if tab => {
                        on_dismiss(window, cx);
                        return;
                    }
                    None => {}
                }
            } else {
                return;
            }
            cx.stop_propagation();
        }
    };
    let options = options.into_iter().zip(&focus).map(|(el, f)| {
        let to_trigger = trigger_focus.clone();
        el.track_focus(f)
            .on_click(move |_, window, cx| window.focus(&to_trigger, cx))
    });
    let back_on_pick = trigger_focus.clone();
    let dismiss_out = move |_: &MouseDownEvent, window: &mut Window, cx: &mut App| {
        if !bounds.get().contains(&window.mouse_position()) {
            on_dismiss(window, cx);
        }
    };
    let selector = format!("{id}-list");
    // A long list (the installed fonts) scrolls inside its popover.
    let list = match search {
        None => select_list(options, colors)
            .id(SharedString::from(selector.clone()))
            .overflow_y_scroll()
            .debug_selector(move || selector.clone())
            .on_mouse_down_out(dismiss_out),
        Some(s) => {
            let rows: Vec<_> = options.collect();
            let empty_selector = format!("{id}-empty");
            let field_selector = format!("{id}-search");
            let body = if rows.is_empty() {
                div()
                    .debug_selector(move || empty_selector.clone())
                    .px(metrics::SPACE_5)
                    .h(small_text_row(metrics::LAYOUT_MENU_ROW))
                    .flex()
                    .items_center()
                    .text_size(metrics::font_size_sm())
                    .text_color(colors.text_muted)
                    .child(s.empty.clone())
                    .into_any_element()
            } else {
                div()
                    .id(SharedString::from(format!("{id}-rows")))
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .children(rows)
                    .into_any_element()
            };
            // The field stays on top; only the rows scroll.
            select_list(std::iter::empty::<Stateful<Div>>(), colors)
                .id(SharedString::from(selector.clone()))
                .debug_selector(move || selector.clone())
                .on_mouse_down_out(dismiss_out)
                .child(
                    crate::controls::field_frame(s.focused, colors, s.border)
                        .debug_selector(move || field_selector.clone())
                        .flex_none()
                        .text_size(metrics::font_size_sm())
                        .mb(metrics::SPACE_2)
                        .child(s.input.clone()),
                )
                .child(body)
                .when_some(s.footer, |d, (focus, footer)| {
                    d.max_h(metrics::LAYOUT_POPOVER_MAX_HEIGHT * 1.5)
                        .child(div().track_focus(&focus).child(footer))
                })
        }
    };
    root.on_key_down(keys)
        .capture_key_down(move |ev: &KeyDownEvent, window, cx| {
            // Enter or Space picks the focused option and closes the list;
            // the focus goes back to the trigger once the pick has run.
            let k = ev.keystroke.key.as_str();
            // In the search field Space types, and Enter picks only a match.
            let in_field = field_focus.as_ref().is_some_and(|f| f.is_focused(window));
            let picks = match k {
                "enter" => !in_field || first.is_some(),
                "space" => !in_field,
                _ => false,
            };
            if picks && !back_on_pick.is_focused(window) {
                let f = back_on_pick.clone();
                window.defer(cx, move |window, cx| window.focus(&f, cx));
            }
        })
        .child(
            // A zero-size box at the trigger's top right; the list hangs one
            // row below it, or flips to end at it when there is no room.
            div().absolute().top_0().right_0().child(
                gpui::deferred(
                    gpui::anchored()
                        .anchor(gpui::Anchor::TopRight)
                        .offset(gpui::point(gpui::px(0.), height))
                        .child(div().py(metrics::SPACE_1).occlude().child(list)),
                )
                .beyond_window()
                .priority(1),
            ),
        )
}

/// A select whose list has a search field on top that the caller owns: the
/// caller filters `rows` itself (so a very long list never builds every row)
/// and `first` is what Enter in the field picks (`None` when no row matches).
/// `empty` is the "No matches" text. The field is `<id>-search`. Like
/// [`select_below`] otherwise: `height` is the trigger's, a press outside or
/// Escape calls `on_dismiss`, and the caller closes the list after a pick.
#[allow(clippy::too_many_arguments)]
pub fn select_with_field(
    id: impl Into<SharedString>,
    trigger: Stateful<Div>,
    height: Pixels,
    rows: Option<Vec<Stateful<Div>>>,
    input: &Entity<TextInput>,
    footer: Option<(FocusHandle, AnyElement)>,
    first: Option<PickFn>,
    empty: SharedString,
    colors: &ThemeColors,
    on_dismiss: impl Fn(&mut Window, &mut App) + 'static,
    window: &mut Window,
    cx: &mut App,
) -> Div {
    let search = SelectSearch {
        input: input.clone(),
        footer,
        first,
        empty,
        border: themes::parla_tokens(cx.theme()).border_control,
        focused: input.focus_handle(cx).is_focused(window),
    };
    select_core(
        id,
        trigger,
        height,
        rows,
        Some(search),
        colors,
        on_dismiss,
        window,
        cx,
    )
}

/// A select with more items than this shows a search field at the top of its
/// list.
pub const SELECT_SEARCH_MIN: usize = 12;

/// What a searchable select keeps between frames: the search field, made on
/// the first open of a long list, and whether this open has focused it.
struct SearchState {
    input: Option<Entity<TextInput>>,
    armed: bool,
}

/// `text` as the filter compares it: accents dropped, lower case.
fn fold_query(text: &str) -> String {
    domain::fold_diacritics(text.trim()).to_lowercase()
}

/// Whether `label` contains `query` (from [`fold_query`]), ignoring case and
/// accents. An ASCII label is compared in place; only a label with accents
/// is folded into a new string.
fn label_matches(label: &str, query: &str) -> bool {
    if query.is_empty() {
        return true;
    }
    if label.is_ascii() {
        return label
            .as_bytes()
            .windows(query.len())
            .any(|w| w.eq_ignore_ascii_case(query.as_bytes()));
    }
    domain::fold_diacritics(label)
        .to_lowercase()
        .contains(query)
}

/// The indexes of `items` that match `text`, in order.
pub fn select_matches(items: &[SharedString], text: &str) -> Vec<usize> {
    let query = fold_query(text);
    (0..items.len())
        .filter(|&i| label_matches(&items[i], &query))
        .collect()
}

/// A [`select`] that builds its own rows from `items` (ids from `option_id`,
/// `selected` carries the check mark). A list longer than
/// [`SELECT_SEARCH_MIN`] shows a search field on top, focused when the list
/// opens and cleared when it closes: typing keeps the rows whose label holds
/// the text, ignoring case and accents, and Enter in the field picks the
/// first. `on_pick` gets the index in `items`, also for a filtered row, and
/// the caller closes the list. A short list behaves as [`select`]. The field
/// is `<id>-search`, the "No matches" row `<id>-empty`.
#[allow(clippy::too_many_arguments)]
pub fn searchable_select(
    id: impl Into<SharedString>,
    trigger: Stateful<Div>,
    open: bool,
    items: &[SharedString],
    selected: Option<usize>,
    option_id: impl Fn(usize) -> SharedString,
    colors: &ThemeColors,
    on_pick: impl Fn(usize, &mut Window, &mut App) + 'static,
    on_dismiss: impl Fn(&mut Window, &mut App) + 'static,
    window: &mut Window,
    cx: &mut App,
) -> Div {
    let id = id.into();
    let a11y = window.is_a11y_active();
    let row = |i: usize| {
        let chosen = selected == Some(i);
        select_option(option_id(i), items[i].clone(), chosen, colors).a11y_option(
            a11y,
            || items[i].clone(),
            chosen,
        )
    };
    let on_pick = Rc::new(on_pick);
    let wire = |i: usize| {
        let on_pick = on_pick.clone();
        move |window: &mut Window, cx: &mut App| on_pick(i, window, cx)
    };
    if items.len() <= SELECT_SEARCH_MIN {
        let rows = open.then(|| {
            (0..items.len())
                .map(|i| crate::controls::on_activate_app(row(i), wire(i)))
                .collect::<Vec<_>>()
        });
        return select_core(
            id,
            trigger,
            metrics::LAYOUT_ROW_COZY,
            rows,
            None,
            colors,
            on_dismiss,
            window,
            cx,
        );
    }
    let state = window.use_keyed_state(
        SharedString::from(format!("{id}-search-state")),
        cx,
        |_, _| SearchState {
            input: None,
            armed: false,
        },
    );
    if !open {
        // Closed: forget the text and the focus, so the next open is fresh.
        let (input, armed) = {
            let s = state.read(cx);
            (s.input.clone(), s.armed)
        };
        if armed {
            state.update(cx, |s, _| s.armed = false);
        }
        if let Some(input) = input
            && !input.read(cx).text().is_empty()
        {
            input.update(cx, |i, cx| i.set_text("", cx));
        }
        return select_core(
            id,
            trigger,
            metrics::LAYOUT_ROW_COZY,
            None,
            None,
            colors,
            on_dismiss,
            window,
            cx,
        );
    }
    let input = match state.read(cx).input.clone() {
        Some(input) => input,
        None => {
            let placeholder = t!(cx, "select-search-placeholder").into_owned();
            let label = t!(cx, "select-search-label").into_owned();
            let input = cx.new(|cx| {
                let mut i = TextInput::new(cx);
                i.set_single_line(true);
                i.set_intercept_down(true);
                i.set_placeholder(placeholder);
                i.set_aria_label(label);
                i
            });
            state.update(cx, |s, _| s.input = Some(input.clone()));
            input
        }
    };
    if !state.read(cx).armed {
        state.update(cx, |s, _| s.armed = true);
        let field = input.focus_handle(cx);
        window.defer(cx, move |window, cx| window.focus(&field, cx));
    }
    let matches = select_matches(items, input.read(cx).text());
    let rows = matches
        .iter()
        .map(|&i| crate::controls::on_activate_app(row(i), wire(i)))
        .collect::<Vec<_>>();
    let first = matches.first().map(|&i| {
        let pick = wire(i);
        Rc::new(pick) as PickFn
    });
    let focused = input.focus_handle(cx).is_focused(window);
    let search = SelectSearch {
        input,
        footer: None,
        first,
        empty: t!(cx, "select-no-matches").into_owned().into(),
        border: themes::parla_tokens(cx.theme()).border_control,
        focused,
    };
    select_core(
        id,
        trigger,
        metrics::LAYOUT_ROW_COZY,
        Some(rows),
        Some(search),
        colors,
        on_dismiss,
        window,
        cx,
    )
}

/// A label with an optional line of help under it, and its control at the
/// right.
pub fn settings_row(
    label: impl Into<SharedString>,
    help: Option<SharedString>,
    control: impl IntoElement,
    colors: &ThemeColors,
    subtle: gpui::Hsla,
) -> Div {
    let help = help.map(|h| {
        div()
            .text_size(metrics::font_size_xs())
            .text_color(subtle)
            .child(h)
            .into_any_element()
    });
    settings_row_with(label, help, control, colors)
}

/// A [`settings_row`] whose help holds key symbols (drawn as icons, spoken by name).
pub fn settings_row_keys(
    label: impl Into<SharedString>,
    help: &crate::keycap::Glyphs,
    control: impl IntoElement,
    colors: &ThemeColors,
    subtle: gpui::Hsla,
) -> Div {
    let help = help
        .row(metrics::ICON_SIZE_SM, subtle)
        .flex_wrap()
        .text_size(metrics::font_size_xs())
        .text_color(subtle)
        .into_any_element();
    settings_row_with(label, Some(help), control, colors)
}

fn settings_row_with(
    label: impl Into<SharedString>,
    help: Option<gpui::AnyElement>,
    control: impl IntoElement,
    colors: &ThemeColors,
) -> Div {
    // A long label wraps by words down to its least width; past that the
    // control moves below it (board Localised: wrap, never clip).
    div()
        .flex()
        .flex_wrap()
        .items_center()
        .gap(metrics::SPACE_5)
        .min_h(metrics::LAYOUT_ROW_COZY)
        .child(
            div()
                .debug_selector(|| "settings-row-label".into())
                .flex()
                .flex_col()
                .flex_1()
                // Long labels wrap at word boundaries instead of being squeezed
                // to one letter per line; the basis makes the control move to
                // its own line when both do not fit (the Localised board:
                // settings help text wraps, never clips).
                .flex_basis(gpui::relative(0.4))
                .min_w(metrics::LAYOUT_SETTINGS_ROW_LABEL_MIN)
                .text_size(metrics::font_size_sm())
                .text_color(colors.text)
                .child(label.into())
                .children(help),
        )
        .child(control)
}

/// A page section: title and description at the left, the controls at the
/// right, a hairline above every section but the first.
pub fn settings_section(
    title: impl Into<SharedString>,
    description: impl Into<SharedString>,
    body: impl IntoElement,
    first: bool,
    colors: &ThemeColors,
    subtle: gpui::Hsla,
    hairline: gpui::Hsla,
) -> Div {
    settings_section_with(
        title,
        description,
        body,
        first,
        subtle,
        hairline,
        colors.text,
    )
}

/// A [`settings_section`] for actions that cannot be undone: the title in
/// `danger`, and the rows inside a hairline box in it (the SettingsAdvanced
/// board's danger zone).
pub fn settings_danger_section(
    title: impl Into<SharedString>,
    description: impl Into<SharedString>,
    body: impl IntoElement,
    first: bool,
    subtle: gpui::Hsla,
    hairline: gpui::Hsla,
    danger: gpui::Hsla,
) -> Div {
    let framed = div()
        .flex()
        .flex_col()
        .p(metrics::SPACE_4)
        .rounded(metrics::RADIUS_MD)
        .border_1()
        .border_color(danger)
        .child(body);
    settings_section_with(title, description, framed, first, subtle, hairline, danger)
}

fn settings_section_with(
    title: impl Into<SharedString>,
    description: impl Into<SharedString>,
    body: impl IntoElement,
    first: bool,
    subtle: gpui::Hsla,
    hairline: gpui::Hsla,
    title_color: gpui::Hsla,
) -> Div {
    div()
        .flex()
        .gap(metrics::SPACE_8)
        .py(metrics::LAYOUT_SETTINGS_SECTION_PAD)
        .when(!first, |d| d.border_t_1().border_color(hairline))
        .child(
            div()
                .flex()
                .flex_col()
                .flex_none()
                .w(metrics::LAYOUT_SETTINGS_LABEL)
                .gap(metrics::SPACE_2)
                .child(
                    div()
                        .text_size(metrics::font_size_sm())
                        .font_weight(metrics::font_weight_semibold())
                        .text_color(title_color)
                        .child(title.into()),
                )
                .child(
                    div()
                        .text_size(metrics::font_size_xs())
                        .text_color(subtle)
                        .child(description.into()),
                ),
        )
        .child(
            div()
                .flex()
                .flex_col()
                .flex_1()
                .min_w_0()
                .max_w(metrics::LAYOUT_SETTINGS_CONTENT_MAX)
                .gap(metrics::SPACE_4)
                .child(body),
        )
}

/// One entry of the Settings navigation; the selected page is washed with the
/// selection colour and set in semibold, with its icon in the accent's soft
/// text colour (subtle text when not selected).
pub fn nav_item(
    id: impl Into<SharedString>,
    icon: crate::icon::IconName,
    label: impl Into<SharedString>,
    selected: bool,
    colors: &ThemeColors,
    subtle: gpui::Hsla,
    accent_text: gpui::Hsla,
) -> Stateful<Div> {
    let id = id.into();
    focusable(&id, colors)
        .flex()
        .items_center()
        .gap(metrics::LAYOUT_SETTINGS_INSET)
        .h(metrics::SPACE_9)
        .px(metrics::LAYOUT_SETTINGS_INSET)
        .rounded(metrics::RADIUS_CHROME)
        .text_size(metrics::font_size_sm())
        .when(selected, |d| {
            d.bg(colors.element_selected)
                .text_color(colors.text)
                .font_weight(metrics::font_weight_semibold())
        })
        .when(!selected, |d| {
            d.text_color(colors.text_muted)
                .font_weight(metrics::font_weight_medium())
                .hover(|h| h.bg(colors.element_hover))
        })
        .child(
            div().flex_none().child(
                crate::icon::Icon::new(icon)
                    .size(metrics::ICON_SIZE_MD)
                    .color(if selected { accent_text } else { subtle }),
            ),
        )
        .child({
            let selector = format!("{id}-label");
            // A long translated name shrinks to an ellipsis instead of
            // running past the fixed-width nav.
            div()
                .debug_selector(move || selector)
                .flex_1()
                .ellipsize()
                .child(label.into())
        })
}

/// Colours of the miniature window on a theme card, read from the theme the
/// card stands for (not from the active one).
#[derive(Clone, Copy, Debug)]
pub struct ThemePreview {
    pub background: gpui::Hsla,
    pub sidebar: gpui::Hsla,
    pub sidebar_text: gpui::Hsla,
    pub text: gpui::Hsla,
    pub accent: gpui::Hsla,
}

/// A theme card: a miniature window in the theme's own colours, its name and
/// whether it is light or dark. The selected one has the accent ring.
pub fn theme_card(
    id: impl Into<SharedString>,
    name: impl Into<SharedString>,
    kind: impl Into<SharedString>,
    selected: bool,
    preview: ThemePreview,
    colors: &ThemeColors,
    subtle: gpui::Hsla,
) -> Stateful<Div> {
    let id = id.into();
    let bar = |color: gpui::Hsla, width: f32, alpha: f32| {
        div()
            .h(metrics::SPACE_2)
            .w(relative(width))
            .rounded(metrics::RADIUS_XS)
            .bg(color.opacity(alpha))
    };
    let sidebar = div()
        .flex()
        .flex_col()
        .flex_none()
        .gap(metrics::SPACE_2)
        .w(metrics::LAYOUT_THEME_PREVIEW_SIDEBAR)
        .p(metrics::SPACE_3)
        .bg(preview.sidebar)
        .child(bar(preview.sidebar_text, 1.0, 0.55))
        .child(bar(preview.sidebar_text, 1.0, 0.55))
        .child(bar(preview.accent, 1.0, 1.0))
        .child(bar(preview.sidebar_text, 1.0, 0.55));
    let main = div()
        .flex()
        .flex_col()
        .flex_1()
        .gap(metrics::SPACE_3)
        .p(metrics::SPACE_4)
        .child(bar(preview.text, 0.6, 1.0))
        .child(bar(preview.text, 0.85, 0.4))
        .child(bar(preview.text, 0.7, 0.4))
        .child(div().flex_1())
        .child(
            div()
                .self_end()
                .w(metrics::SPACE_8)
                .h(metrics::SPACE_4)
                .rounded(metrics::RADIUS_XS)
                .bg(preview.accent),
        );
    focusable(&id, colors)
        .flex()
        .flex_col()
        .flex_none()
        .gap(metrics::SPACE_3)
        .w(metrics::LAYOUT_THEME_CARD_WIDTH)
        .p(metrics::SPACE_3)
        .rounded(metrics::RADIUS_LG)
        .border_1()
        .border_color(if selected {
            colors.element_background
        } else {
            colors.border
        })
        .bg(colors.surface_background)
        .when(selected, |d| d.shadow(accent_ring(colors)))
        .child(
            div()
                .flex()
                .h(metrics::LAYOUT_THEME_PREVIEW_HEIGHT)
                .rounded(metrics::RADIUS_SM)
                .overflow_hidden()
                .border_1()
                .border_color(colors.border)
                .bg(preview.background)
                .child(sidebar)
                .child(main),
        )
        .child(
            div()
                .flex()
                // The kind label sits on the first line of a wrapped name.
                .items_start()
                .gap(metrics::SPACE_3)
                .px(metrics::SPACE_1)
                .pb(metrics::SPACE_1)
                .text_size(metrics::font_size_xs())
                .font_weight(metrics::font_weight_semibold())
                .text_color(colors.text)
                // A long name (Parla High Contrast Light, a user's own) wraps
                // instead of running into the kind label.
                .child(div().flex_1().min_w_0().child(name.into()))
                .child(
                    div()
                        .flex_none()
                        .font_weight(metrics::font_weight_medium())
                        .text_color(subtle)
                        .child(kind.into()),
                ),
        )
}

/// The "Import theme…" card after the theme cards: a theme card's size with
/// a dashed outline, muted text and an upload icon.
pub fn import_theme_card(
    id: impl Into<SharedString>,
    label: impl Into<SharedString>,
    colors: &ThemeColors,
) -> Stateful<Div> {
    let id = id.into();
    focusable(&id, colors)
        .flex()
        .flex_col()
        .flex_none()
        .items_center()
        .justify_center()
        .gap(metrics::SPACE_3)
        .w(metrics::LAYOUT_THEME_CARD_WIDTH)
        .h(metrics::LAYOUT_THEME_CARD_HEIGHT)
        .rounded(metrics::RADIUS_LG)
        .border_1()
        .border_dashed()
        .border_color(colors.border)
        .bg(colors.surface_background)
        .text_size(metrics::font_size_xs())
        .font_weight(metrics::font_weight_semibold())
        .text_color(colors.text_muted)
        .hover(|h| h.bg(colors.element_hover))
        .child(
            crate::icon::Icon::new(crate::icon::IconName::Upload)
                .size(metrics::ICON_SIZE_LG)
                .color(colors.text_muted),
        )
        .child(label.into())
}

/// The drag a [`slider`] press starts: it names the slider, so another
/// slider's drag is ignored. A drag lives in the app, not in the view, so it
/// survives the re-render each value change causes.
struct SliderDrag {
    id: SharedString,
}

/// The empty preview a slider drag shows under the pointer.
struct SliderNoPreview;

impl Render for SliderNoPreview {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
    }
}

/// Called with a [`slider`]'s new, snapped value.
pub type SliderChange = Rc<dyn Fn(f32, &mut Window, &mut App)>;

/// A horizontal slider over `min..=max`: a press sets the value at the
/// pointer, dragging it follows the pointer (measured from the slider's own
/// hit box, so it works anywhere in the window), Left/Right (and Up/Down) step it, Home/End go to the ends. It is
/// a tab stop with the focus ring and speaks its value; `on_change` gets the
/// snapped value.
#[allow(clippy::too_many_arguments)]
pub fn slider(
    id: impl Into<SharedString>,
    name: impl Into<SharedString>,
    value_text: impl Into<SharedString>,
    min: f32,
    max: f32,
    step: f32,
    value: f32,
    colors: &ThemeColors,
    accent: gpui::Hsla,
    on_change: SliderChange,
) -> Stateful<Div> {
    let id = id.into();
    let selector = id.to_string();
    let range = (max - min).max(f32::EPSILON);
    let fraction = ((value - min) / range).clamp(0.0, 1.0);
    let bounds: Rc<Cell<Bounds<Pixels>>> = Rc::default();
    let record = bounds.clone();
    let track = div()
        .relative()
        .w_full()
        .h(metrics::SPACE_2)
        .rounded(metrics::RADIUS_FULL)
        .bg(colors.border_strong)
        .child(
            div()
                .absolute()
                .top_0()
                .left_0()
                .h_full()
                .w(relative(fraction))
                .rounded(metrics::RADIUS_FULL)
                .bg(accent),
        )
        .child(
            div()
                .absolute()
                .top(relative(0.5))
                .left(relative(fraction))
                .mt(-metrics::SPACE_4)
                .ml(-metrics::SPACE_4)
                .size(metrics::SPACE_6)
                .rounded(metrics::RADIUS_FULL)
                .border_1()
                .border_color(colors.border_strong)
                .bg(colors.surface_background)
                .shadow_md(),
        );
    let hit = div()
        .relative()
        .flex()
        .items_center()
        .w(metrics::LAYOUT_SETTINGS_SLIDER_WIDTH)
        .h(metrics::SPACE_7)
        .child(track)
        .child(
            gpui::canvas(move |b, _, _| record.set(b), |_, _, _, _| {})
                .absolute()
                .top_0()
                .left_0()
                .size_full(),
        );
    let down = on_change.clone();
    let down_bounds = bounds.clone();
    let moves = on_change.clone();
    let keys = on_change;
    let drag_id = id.clone();
    let mine = id.clone();
    div()
        .id(id)
        .debug_selector(move || selector.clone())
        .role(gpui::Role::Slider)
        .aria_label(name)
        .aria_value(value_text)
        .aria_numeric_value(f64::from(value))
        .aria_min_numeric_value(f64::from(min))
        .aria_max_numeric_value(f64::from(max))
        .flex()
        .flex_none()
        .cursor_pointer()
        .tab_stop(true)
        .focusable()
        .focus_visible(focus_style(colors))
        .rounded(metrics::RADIUS_SM)
        .child(hit)
        .on_mouse_down(
            MouseButton::Left,
            move |ev: &MouseDownEvent, window: &mut Window, cx: &mut App| {
                let b = down_bounds.get();
                if b.size.width > gpui::px(0.0) {
                    let f = ((ev.position.x - b.origin.x) / b.size.width).clamp(0.0, 1.0);
                    down(snap_to(min + f * (max - min), min, max, step), window, cx);
                }
            },
        )
        .on_drag(
            SliderDrag { id: drag_id },
            |_: &SliderDrag, _, _, cx: &mut App| cx.new(|_| SliderNoPreview),
        )
        .on_drag_move::<SliderDrag>(move |ev, window: &mut Window, cx: &mut App| {
            if ev.drag(cx).id != mine {
                return;
            }
            let b = ev.bounds;
            if b.size.width > gpui::px(0.0) {
                let f = ((ev.event.position.x - b.origin.x) / b.size.width).clamp(0.0, 1.0);
                moves(snap_to(min + f * (max - min), min, max, step), window, cx);
            }
        })
        .on_key_down(
            move |ev: &KeyDownEvent, window: &mut Window, cx: &mut App| {
                let next = match ev.keystroke.key.as_str() {
                    "left" | "down" => snap_to(value - step, min, max, step),
                    "right" | "up" => snap_to(value + step, min, max, step),
                    "home" => min,
                    "end" => max,
                    _ => return,
                };
                keys(next, window, cx);
                cx.stop_propagation();
            },
        )
}

/// `value` rounded to `step` between `min` and `max` (the slider's snap).
pub fn snap_to(value: f32, min: f32, max: f32, step: f32) -> f32 {
    let steps = ((value - min) / step).round();
    (min + steps * step).clamp(min, max)
}

/// How much an unavailable control's colours are dimmed.
const DISABLED: f32 = 0.4;

/// An accent preset swatch: a round chip in `fill` with the preset name under
/// it. The selected one has a ring in the text colour and a check mark in
/// `text_on_accent` (white on the light fills, near black on the dark ones).
/// A disabled one dims its fill, ring, check and label with
/// [`themes::color::faded`]: element opacity would let the ring behind the
/// fill and the check over it show through.
pub fn accent_swatch(
    id: impl Into<SharedString>,
    name: impl Into<SharedString>,
    fill: gpui::Hsla,
    selected: bool,
    enabled: bool,
    colors: &ThemeColors,
) -> Stateful<Div> {
    let id = id.into();
    let fade = |colour: gpui::Hsla| {
        if enabled {
            colour
        } else {
            themes::color::faded(colour, colors.background, DISABLED)
        }
    };
    let chip = div()
        .flex()
        .items_center()
        .justify_center()
        .size(metrics::LAYOUT_ACCENT_SWATCH)
        .rounded(metrics::RADIUS_FULL)
        .bg(fade(fill))
        .text_color(colors.text_on_accent)
        .when(selected, |d| {
            d.child(
                crate::icon::Icon::new(crate::icon::IconName::Check)
                    .size(metrics::ICON_SIZE_MD)
                    .color(fade(colors.text_on_accent)),
            )
            .shadow(vec![
                gpui::BoxShadow {
                    color: fade(colors.background),
                    offset: gpui::point(gpui::px(0.0), gpui::px(0.0)),
                    blur_radius: gpui::px(0.0),
                    spread_radius: metrics::SPACE_1,
                    inset: false,
                },
                gpui::BoxShadow {
                    color: fade(colors.text),
                    offset: gpui::point(gpui::px(0.0), gpui::px(0.0)),
                    blur_radius: gpui::px(0.0),
                    spread_radius: metrics::SPACE_2,
                    inset: false,
                },
            ])
        });
    focusable(&id, colors)
        .flex()
        .flex_col()
        .items_center()
        .gap(metrics::SPACE_3)
        .p(metrics::SPACE_2)
        .rounded(metrics::RADIUS_SM)
        .child(chip)
        .child(
            div()
                .text_size(metrics::font_size_xs())
                .font_weight(metrics::font_weight_medium())
                .text_color(fade(colors.text_muted))
                .child(name.into()),
        )
}

/// `el` shown as unavailable: out of the tab order, no pointer, and
/// described as unavailable for assistive tech. Nothing is wired to it. It
/// does not fade the element: its caller dims the element's own colours,
/// because GPUI Fast multiplies element opacity into every paint and
/// overlapping children (a check over its fill, a ring behind it) would show
/// through each other.
pub fn disabled(el: Stateful<Div>, l: &i18n::Localizer) -> Stateful<Div> {
    el.tab_stop(false)
        .cursor_default()
        .aria_description(crate::a11y::unavailable(l))
}

/// The 2 px accent ring of a selected card, outside its border.
fn accent_ring(colors: &ThemeColors) -> Vec<gpui::BoxShadow> {
    vec![gpui::BoxShadow {
        color: colors.element_background,
        offset: gpui::point(gpui::px(0.0), gpui::px(0.0)),
        blur_radius: gpui::px(0.0),
        spread_radius: metrics::SPACE_1,
        inset: false,
    }]
}

/// A density card: its title over `rows` sample list rows, tall for cozy and
/// short for compact.
pub fn density_card(
    id: impl Into<SharedString>,
    title: impl Into<SharedString>,
    rows: usize,
    cozy: bool,
    selected: bool,
    colors: &ThemeColors,
) -> Stateful<Div> {
    let id = id.into();
    let widths = [0.55_f32, 0.4, 0.65];
    let mut list = div().flex().flex_col().gap(metrics::SPACE_4);
    for w in widths.into_iter().cycle().take(rows) {
        list = list.child(
            div()
                .flex()
                .items_center()
                .gap(metrics::SPACE_3)
                .when(cozy, |d| d.py(metrics::SPACE_1))
                .child(
                    div()
                        .flex_none()
                        .size(if cozy {
                            metrics::SPACE_7
                        } else {
                            metrics::SPACE_5
                        })
                        .rounded(metrics::RADIUS_XS)
                        .bg(colors.border_strong),
                )
                .child(
                    div()
                        .h(metrics::SPACE_3)
                        .w(relative(w))
                        .rounded(metrics::RADIUS_XS)
                        .bg(colors.border_strong),
                ),
        );
    }
    focusable(&id, colors)
        .flex()
        .flex_col()
        .flex_none()
        .gap(metrics::SPACE_4)
        .w(metrics::LAYOUT_DENSITY_CARD_WIDTH)
        .p(metrics::LAYOUT_SETTINGS_INSET)
        .rounded(metrics::RADIUS_LG)
        .border_1()
        .border_color(if selected {
            colors.element_background
        } else {
            colors.border
        })
        .bg(colors.surface_background)
        .when(selected, |d| d.shadow(accent_ring(colors)))
        .text_size(metrics::font_size_sm())
        .font_weight(metrics::font_weight_semibold())
        .text_color(colors.text)
        .child(title.into())
        .child(list)
}

/// A radio option: a radio mark beside a title and one line of description;
/// the selected one has the accent ring.
pub fn radio_card(
    id: impl Into<SharedString>,
    title: impl Into<SharedString>,
    description: impl Into<SharedString>,
    selected: bool,
    colors: &ThemeColors,
    muted: gpui::Hsla,
) -> Stateful<Div> {
    let id = id.into();
    // The board's radio: a ring with a hollow centre, 5 pt of accent when
    // selected (a 16 pt circle with a 6 pt well).
    let radio = if selected {
        div()
            .flex()
            .flex_none()
            .items_center()
            .justify_center()
            .mt(metrics::SPACE_1)
            .size(metrics::SPACE_6)
            .rounded(metrics::RADIUS_FULL)
            .bg(colors.element_background)
            .child(
                div()
                    .size(metrics::SPACE_3)
                    .rounded(metrics::RADIUS_FULL)
                    .bg(colors.surface_background),
            )
    } else {
        div()
            .flex_none()
            .mt(metrics::SPACE_1)
            .size(metrics::SPACE_6)
            .rounded(metrics::RADIUS_FULL)
            .border_1()
            .border_color(colors.border_strong)
    };
    focusable(&id, colors)
        .flex()
        .flex_1()
        .gap(metrics::SPACE_4)
        .p(metrics::SPACE_5)
        .rounded(metrics::RADIUS_LG)
        .border_1()
        .border_color(if selected {
            colors.element_background
        } else {
            colors.border
        })
        .bg(colors.surface_background)
        .when(selected, |d| {
            // A 1 px accent ring outside the border, not the cards' 2 px one.
            d.shadow(vec![gpui::BoxShadow {
                color: colors.element_background,
                offset: gpui::point(gpui::px(0.0), gpui::px(0.0)),
                blur_radius: gpui::px(0.0),
                spread_radius: gpui::px(1.0),
                inset: false,
            }])
        })
        .child(radio)
        .child(
            div()
                .flex()
                .flex_col()
                .min_w_0()
                .text_size(metrics::font_size_sm())
                .font_weight(metrics::font_weight_semibold())
                .text_color(colors.text)
                .child(title.into())
                .child(
                    div()
                        .text_size(metrics::font_size_xs())
                        .font_weight(metrics::font_weight_regular())
                        .text_color(muted)
                        .child(description.into()),
                ),
        )
}

/// A keyword chip: the word and a 12 pt cross; activating it removes the word.
pub fn keyword_chip(
    id: impl Into<SharedString>,
    word: &str,
    colors: &ThemeColors,
    accent_text: gpui::Hsla,
) -> Stateful<Div> {
    let id = id.into();
    let word: SharedString = word.to_string().into();
    focusable(&id, colors)
        .flex()
        .items_center()
        .gap(metrics::SPACE_2)
        .h(metrics::ruled_rows(
            metrics::LAYOUT_ROW_COMPACT,
            &[metrics::font_size_xs()],
            2,
        ))
        .px(metrics::SPACE_5)
        .rounded(metrics::RADIUS_FULL)
        .border_1()
        .border_color(gpui::transparent_black())
        .bg(colors.accent_soft)
        .text_color(accent_text)
        .text_size(metrics::font_size_xs())
        .font_weight(metrics::font_weight_medium())
        .child(word)
        .child(
            crate::icon::Icon::new(crate::icon::IconName::X)
                .size(metrics::font_size_xs())
                .color(accent_text),
        )
}

/// The keyword box: the chips, then the field that adds the next one.
pub fn keyword_field(
    chips: impl IntoIterator<Item = Stateful<Div>>,
    input: Entity<TextInput>,
    focused: bool,
    colors: &ThemeColors,
    border: gpui::Hsla,
) -> Div {
    div()
        .flex()
        .flex_wrap()
        .items_center()
        .gap(metrics::SPACE_3)
        .p(metrics::SPACE_3)
        .rounded(metrics::RADIUS_MD)
        .border_1()
        .border_color(border)
        .bg(colors.surface_background)
        .text_size(metrics::font_size_sm())
        .when(focused, |d| {
            d.border_color(gpui::transparent_black())
                .shadow(crate::controls::ring(colors))
        })
        .children(chips)
        .child(
            div()
                .debug_selector(|| "settings-keyword-input".to_string())
                .flex_1()
                .min_w(metrics::LAYOUT_FIELD_SM)
                .px(metrics::SPACE_3)
                .child(input),
        )
}

/// An HH:MM field around a text input; `border` is `border_control`, or the
/// error colour while the text is not a time. The board's `.time`: 32 pt tall
/// in the code face.
pub fn time_field(
    id: impl Into<SharedString>,
    input: Entity<TextInput>,
    focused: bool,
    colors: &ThemeColors,
    border: gpui::Hsla,
    code_font: SharedString,
) -> Div {
    let selector = id.into().to_string();
    crate::controls::field_frame(focused, colors, border)
        .debug_selector(move || selector.clone())
        .flex_none()
        .h(metrics::ruled_rows(
            metrics::SPACE_9,
            &[metrics::font_size_sm()],
            2,
        ))
        .min_h(metrics::ruled_rows(
            metrics::SPACE_9,
            &[metrics::font_size_sm()],
            2,
        ))
        .py_0()
        .w(metrics::LAYOUT_TIME_FIELD_WIDTH)
        .font_family(code_font)
        .font_weight(metrics::font_weight_medium())
        .text_size(metrics::font_size_sm())
        .child(input)
}

/// `text` as `HH:MM` (`8:05` becomes `08:05`), or `None` when it is not a
/// 24-hour time.
pub fn parse_time(text: &str) -> Option<String> {
    let (h, m) = text.trim().split_once(':')?;
    let ok =
        |s: &str, n: usize| (1..=n).contains(&s.len()) && s.bytes().all(|b| b.is_ascii_digit());
    if !ok(h, 2) || m.len() != 2 || !ok(m, 2) {
        return None;
    }
    let (h, m): (u8, u8) = (h.parse().ok()?, m.parse().ok()?);
    (h < 24 && m < 60).then(|| format!("{h:02}:{m:02}"))
}

/// `words` plus `text` as one more keyword, or `None` when `text` is blank or
/// already listed (case does not matter).
pub fn add_keyword(words: &[String], text: &str) -> Option<Vec<String>> {
    let word = text.trim();
    let lower = word.to_lowercase();
    if word.is_empty() || words.iter().any(|w| w.trim().to_lowercase() == lower) {
        return None;
    }
    let mut next = words.to_vec();
    next.push(word.to_string());
    Some(next)
}

/// A notice above a page: the error ground with the message.
pub fn notice(
    id: impl Into<SharedString>,
    message: impl Into<SharedString>,
    soft: gpui::Hsla,
    colors: &ThemeColors,
) -> Div {
    let selector = id.into().to_string();
    div()
        .debug_selector(move || selector.clone())
        .flex()
        .items_center()
        .p(metrics::SPACE_5)
        .rounded(metrics::RADIUS_MD)
        .bg(soft)
        .border_1()
        .border_color(colors.border)
        .text_size(metrics::font_size_sm())
        .text_color(colors.text)
        .child(message.into())
}

/// One end of a [`stepper`]: a square `−` or `+`. `name` is its accessible
/// name and tooltip ("Increase cache limit"). At the end of its range
/// (`enabled` false) it is muted, takes no focus and has no hover.
pub fn stepper_button(
    id: impl Into<SharedString>,
    label: impl Into<SharedString>,
    name: impl Into<SharedString>,
    enabled: bool,
    colors: &ThemeColors,
) -> Stateful<Div> {
    let id = id.into();
    let name: SharedString = name.into();
    let el = if enabled {
        focusable(&id, colors)
            .text_color(colors.text)
            .hover(|h| h.bg(colors.element_hover))
    } else {
        let selector = id.to_string();
        div()
            .id(id.clone())
            .debug_selector(move || selector.clone())
            .text_color(colors.text_muted)
    };
    el.role(gpui::Role::Button)
        .aria_label(name.clone())
        .tooltip(crate::reactions::tooltip_shared(name))
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .size(metrics::text_rows(
            metrics::LAYOUT_ROW_COMPACT,
            &[metrics::font_size_md()],
        ))
        .rounded(metrics::RADIUS_SM)
        .text_size(metrics::font_size_md())
        .child(label.into())
}

/// A number with its unit between a decrease and an increase button, in the
/// boards' `.num` frame: 32 pt tall with the `border.strong` edge, the number
/// in the mono face in a fixed minimum width so stacked steppers line up, and
/// the unit in a cell on `sunken` behind a divider. `dec` and `inc` come from
/// [`stepper_button`].
#[allow(clippy::too_many_arguments)]
pub fn stepper(
    dec: Stateful<Div>,
    value: impl Into<SharedString>,
    unit: impl Into<SharedString>,
    inc: Stateful<Div>,
    colors: &ThemeColors,
    subtle: gpui::Hsla,
    sunken: gpui::Hsla,
    code_font: SharedString,
) -> Div {
    let unit: SharedString = unit.into();
    div()
        .flex()
        .flex_none()
        .items_center()
        .h(metrics::SPACE_9)
        .rounded(metrics::RADIUS_MD)
        .border_1()
        .border_color(colors.border_strong)
        .bg(colors.surface_background)
        .overflow_hidden()
        .child(div().flex_none().px(metrics::SPACE_1).child(dec))
        .child(
            div()
                .flex()
                .items_center()
                .justify_center()
                .min_w(metrics::LAYOUT_STEPPER_VALUE)
                .font_family(code_font)
                .text_size(metrics::font_size_xs())
                .font_weight(metrics::font_weight_medium())
                .text_color(colors.text)
                .child(value.into()),
        )
        // A unitless count (an empty `unit`) draws no unit cell.
        .when(!unit.is_empty(), |el| {
            el.child(
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .h_full()
                    .px(metrics::SPACE_4)
                    .border_l_1()
                    .border_color(colors.border)
                    .bg(sunken)
                    .text_size(metrics::font_size_xs())
                    .text_color(subtle)
                    .child(unit),
            )
        })
        .child(
            div()
                .flex_none()
                .h_full()
                .flex()
                .items_center()
                .px(metrics::SPACE_1)
                .border_l_1()
                .border_color(colors.border)
                .child(inc),
        )
}

/// A small uppercase tag on a soft ground (the MCP tool list's READ and
/// WRITE): 20 pt tall in bold. GPUI has no letter spacing, so the board's
/// 0.04em tracking is not applied.
pub fn tag(label: impl Into<SharedString>, soft: gpui::Hsla, text: gpui::Hsla) -> Div {
    div()
        .flex()
        .flex_none()
        .items_center()
        .h(metrics::scaled_box(metrics::SPACE_5, FontSize::Xs2))
        .px(metrics::SPACE_4)
        .rounded(metrics::RADIUS_FULL)
        .bg(soft)
        .text_color(text)
        .text_size(metrics::font_size_2xs())
        .font_weight(metrics::font_weight_bold())
        .child(label.into())
}

/// A status pill (the board's `.stat`): a dot in the text colour and the
/// label on the soft ground, 22 high.
pub fn status_pill(label: impl Into<SharedString>, soft: gpui::Hsla, text: gpui::Hsla) -> Div {
    div()
        .flex()
        .flex_none()
        .items_center()
        .gap(metrics::SPACE_3)
        .h(metrics::text_rows(
            metrics::LAYOUT_STATUS_PILL,
            &[metrics::font_size_2xs()],
        ))
        .px(metrics::SPACE_4)
        .rounded(metrics::RADIUS_FULL)
        .bg(soft)
        .text_color(text)
        .text_size(metrics::font_size_2xs())
        .font_weight(metrics::font_weight_semibold())
        .child(
            div()
                .flex_none()
                .size(metrics::SPACE_3)
                .rounded(metrics::RADIUS_FULL)
                .bg(text),
        )
        .child(label.into())
}
