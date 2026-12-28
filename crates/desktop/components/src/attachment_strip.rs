//! Two or more files of a message: one row of same-height tiles that scrolls
//! sideways, or in a narrow column one tile under another. The maths is pure;
//! the timeline wires the tiles' clicks.

use std::ops::Range;

use gpui::{
    AnyElement, App, AvailableSpace, Bounds, Div, Element, ElementId, GlobalElementId,
    InspectorElementId, IntoElement, LayoutId, Pixels, SharedString, Stateful, Style, Window, div,
    prelude::*, px, relative, size,
};
use i18n::Localizer;
use media::MediaImage;
use themes::Theme;
use themes::metrics::*;

use crate::controls::{IconButtonSize, focus_style, icon_button_sized};
use crate::files::{Card, format_size, type_badge_text};
use crate::icon::{Icon, IconName};

/// Width of a tile and the gap to the next one.
pub(crate) fn step() -> f32 {
    LAYOUT_ATTACHMENT_TILE_WIDTH.as_f32() + SPACE_4.as_f32()
}

/// Width of a strip of `count` tiles.
pub fn content_width(count: usize) -> f32 {
    (count as f32 * step() - SPACE_4.as_f32()).max(0.0)
}

/// A column narrower than this wraps the tiles instead of scrolling them.
pub(crate) fn is_narrow(width: f32) -> bool {
    width < step() + SPACE_12.as_f32()
}

/// Height of a strip of `count` tiles in a column `width` wide.
fn height(count: usize, width: f32) -> f32 {
    let rows = if is_narrow(width) { count } else { 1 } as f32;
    let tile = LAYOUT_ATTACHMENT_TILE_HEIGHT.as_f32();
    rows * (tile + SPACE_4.as_f32()) - SPACE_4.as_f32() + 2.0 * SPACE_2.as_f32()
}

/// The strip's row and arrows, arranged once the column's width is known, so
/// the first frame is right and the message list gets the true height.
pub(crate) struct Fit {
    count: usize,
    row: Option<Stateful<Div>>,
    arrows: [Option<Div>; 2],
    /// Only the tiles near a wide viewport were told to load their picture.
    lazy: bool,
}

impl Fit {
    pub(crate) fn new(
        count: usize,
        row: Stateful<Div>,
        arrows: [Option<Div>; 2],
        lazy: bool,
    ) -> Self {
        Self {
            count,
            row: Some(row),
            arrows,
            lazy,
        }
    }
}

impl Element for Fit {
    type RequestLayoutState = ();
    type PrepaintState = Option<AnyElement>;

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static core::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        window: &mut Window,
        _: &mut App,
    ) -> (LayoutId, ()) {
        let mut style = Style::default();
        style.size.width = relative(1.).into();
        let count = self.count;
        let id = window.request_measured_layout(style, move |known, available, _, _| {
            let width = known.width.unwrap_or(match available.width {
                AvailableSpace::Definite(w) => w,
                AvailableSpace::MinContent => px(0.),
                AvailableSpace::MaxContent => px(content_width(count)),
            });
            size(width, px(height(count, width.as_f32())))
        });
        (id, ())
    }

    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) -> Option<AnyElement> {
        let row = self.row.take()?;
        let width = bounds.size.width.as_f32();
        let narrow = is_narrow(width);
        // The tiles were built for the last painted width. A column that just
        // turned narrow stacks them all in view, so draw once more to load the
        // rest (by then the scroll handle holds this width).
        if self.lazy && narrow && width > 0.0 {
            let view = window.current_view();
            window.defer(cx, move |_, cx| cx.notify(view));
        }
        let arrows = std::mem::take(&mut self.arrows);
        let mut child = div()
            .debug_selector(|| "attachment-strip".into())
            .group("attachment-strip")
            .relative()
            .size_full()
            .py(SPACE_2)
            .child(if narrow { row.flex_wrap() } else { row })
            .children(arrows.into_iter().flatten().filter(|_| !narrow))
            .into_any_element();
        child.layout_as_root(bounds.size.map(AvailableSpace::Definite), window, cx);
        child.prepaint_at(bounds.origin, window, cx);
        Some(child)
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        _: Bounds<Pixels>,
        _: &mut (),
        child: &mut Option<AnyElement>,
        window: &mut Window,
        cx: &mut App,
    ) {
        if let Some(child) = child {
            child.paint(window, cx);
        }
    }
}

/// The tiles that may load their picture: those in the viewport at scroll
/// offset `x` (zero or negative) and one on each side.
pub fn visible(x: f32, viewport: f32, count: usize) -> Range<usize> {
    let first = ((-x / step()).floor().max(0.0) as usize).saturating_sub(1);
    let last = ((-x + viewport) / step()).ceil().max(0.0) as usize + 1;
    first.min(count)..last.min(count)
}

/// The offset after an arrow press: one viewport, less a tile, inside the strip.
pub fn page(x: f32, viewport: f32, content: f32, forward: bool) -> f32 {
    let max = (content - viewport).max(0.0);
    let by = (viewport - step()).max(step());
    if forward {
        (x - by).max(-max)
    } else {
        (x + by).min(0.0)
    }
}

/// One tile's surface: the picture covering it, or a badge with the name. The
/// timeline adds the click and keyboard handlers.
pub fn tile(
    card: &Card,
    theme: &Theme,
    l: &Localizer,
    id: impl Into<ElementId>,
    load: bool,
) -> Stateful<Div> {
    let colors = theme.colors();
    let tokens = themes::parla_tokens(theme);
    let inner = (
        LAYOUT_ATTACHMENT_TILE_WIDTH.as_f32() - 2.0,
        LAYOUT_ATTACHMENT_TILE_HEIGHT.as_f32() - 2.0,
    );
    let base = div()
        .id(id)
        .size_full()
        .flex()
        .flex_col()
        .items_center()
        .justify_center()
        .overflow_hidden()
        .rounded(radius_md())
        .border_1()
        .border_color(colors.border)
        .bg(colors.surface_background)
        .text_size(font_size_xs())
        .text_color(colors.text);
    let picture = |src: &domain::ImageRef, name: &str| {
        MediaImage::new(src.clone(), name.to_string())
            .max_size(inner.0, inner.1)
            .cover()
            .into_any_element()
    };
    let label = |name: &str, meta: String| {
        div()
            .flex()
            .flex_col()
            .items_center()
            .w_full()
            .px(SPACE_4)
            .child(
                div()
                    .max_w_full()
                    .truncate()
                    .font_weight(font_weight_semibold())
                    .child(name.to_string()),
            )
            .child(
                div()
                    .max_w_full()
                    .truncate()
                    .text_color(tokens.text_subtle)
                    .child(meta),
            )
    };
    let badge = |name: &str, icon: IconName| {
        div()
            .flex()
            .items_center()
            .justify_center()
            .w(LAYOUT_MSG_AVATAR)
            .h(SPACE_10)
            .mb(SPACE_4)
            .rounded(radius_sm())
            .bg(tokens.signal_soft)
            .text_color(tokens.signal_text)
            .text_size(font_size_3xs())
            .font_weight(font_weight_bold())
            .child(match type_badge_text(name) {
                Some(k) => div().child(k).into_any_element(),
                None => Icon::new(icon)
                    .size(ICON_SIZE_MD)
                    .color(tokens.signal_text)
                    .into_any_element(),
            })
    };
    let file = |name: &str, size: u64| {
        [
            badge(name, IconName::File).into_any_element(),
            label(name, format_size(size, l)).into_any_element(),
        ]
    };
    match card {
        Card::Tombstone => base
            .text_color(colors.text_muted)
            .child(t!(l, "file-deleted").into_owned()),
        Card::Image { src, name, .. } => base.children(load.then(|| picture(src, name))),
        Card::Pdf {
            thumb: Some(src),
            name,
            size,
        } => base
            .relative()
            .children(load.then(|| picture(src, name)))
            .child(
                div()
                    .absolute()
                    .bottom_0()
                    .left_0()
                    .w_full()
                    .py(SPACE_2)
                    .bg(colors.surface_background)
                    .child(label(name, format_size(*size, l))),
            ),
        Card::Pdf { name, size, .. } | Card::Plain { name, size } => {
            base.children(file(name, *size))
        }
        Card::ImagePlaceholder { name, size } => base.children(file(name, *size)).child(
            div()
                .text_color(colors.text_accent)
                .child(t!(l, "file-click-to-show").into_owned()),
        ),
        Card::List { name } => base
            .child(badge("", IconName::Grid))
            .child(label(name, t!(l, "file-list").into_owned())),
        Card::Canvas { name } => base
            .child(badge("", IconName::File))
            .child(label(name, t!(l, "file-canvas").into_owned())),
        // Snippets and clips keep their own cards under the strip.
        Card::Snippet(s) => base.child(s.name.clone()),
        Card::Clip { name, .. } => base.child(name.clone()),
    }
}

/// An icon button of a tile's hover actions: hidden until the tile is hovered
/// or the button has the keyboard focus.
pub fn action(
    id: impl Into<ElementId>,
    icon: IconName,
    label: SharedString,
    theme: &Theme,
    on_activate: impl Fn(&mut gpui::Window, &mut gpui::App) + 'static,
) -> Stateful<Div> {
    let colors = theme.colors();
    let ring = focus_style(colors);
    icon_button_sized(
        id,
        icon,
        label.clone(),
        IconButtonSize::Small,
        colors,
        on_activate,
    )
    .bg(colors.elevated_surface_background)
    .opacity(0.0)
    .group_hover("attachment-tile", |s| s.opacity(1.0))
    .focus_visible(move |s| ring(s).opacity(1.0))
    .role(gpui::Role::Button)
    .aria_label(label)
}
