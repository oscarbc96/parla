//! The two states of a pane that waits for the provider: a skeleton while the
//! first page is in flight (the States board's Loading frame) and a short
//! error with one Retry button when it failed. Presentation only: the host
//! pane owns the data and the retry.

use gpui::{
    AnyElement, App, Context, Div, InteractiveElement as _, IntoElement, ParentElement as _,
    StatefulInteractiveElement as _, Styled as _, div,
};
use themes::{ActiveTheme, metrics, parla_tokens};

use crate::controls::{ButtonKind, button, on_activate};

/// The skeleton's shimmer (the board's `.sk`): `bg.sunken` to `bg.active` and
/// back across the shape. GPUI gradients have two stops, so each shape is two
/// halves that meet at the brighter middle.
fn shimmer(shape: Div, radius: gpui::Pixels, sunken: gpui::Hsla, active: gpui::Hsla) -> Div {
    let half = |from: gpui::Hsla, to: gpui::Hsla| {
        div().flex_1().h_full().bg(gpui::linear_gradient(
            90.0,
            gpui::linear_color_stop(from, 0.0),
            gpui::linear_color_stop(to, 1.0),
        ))
    };
    shape
        .flex()
        .child(half(sunken, active).rounded_l(radius))
        .child(half(active, sunken).rounded_r(radius))
}

/// One placeholder bar, `width` a fraction of the line (percent).
fn bar(width: f32, height: gpui::Pixels, sunken: gpui::Hsla, active: gpui::Hsla) -> Div {
    shimmer(
        div().h(height).w(gpui::relative(width / 100.0)),
        metrics::RADIUS_SM,
        sunken,
        active,
    )
}

/// The small loading ring before the label (the board's 12px spinner): a
/// `border.strong` circle with its top quarter in `signal`. It does not turn:
/// a spinning ring would repaint every frame while history loads.
fn ring(strong: gpui::Hsla, signal: gpui::Hsla) -> Div {
    div()
        .debug_selector(|| "loading-ring".into())
        .relative()
        .flex_none()
        .size(metrics::SPACE_5)
        .rounded(metrics::RADIUS_FULL)
        .border_2()
        .border_color(strong)
        .child(
            div()
                .absolute()
                .top(-metrics::SPACE_1)
                .left(-metrics::SPACE_1)
                .size(metrics::SPACE_5)
                .rounded(metrics::RADIUS_FULL)
                .border_t_2()
                .border_color(signal),
        )
}

/// Placeholder message rows (avatar and text bars, an image block in the
/// newest), bottom aligned like the real rows, with the loading ring and
/// `label` under them. `rows` is how many to draw.
pub fn skeleton(key: &'static str, rows: usize, label: String, cx: &App) -> Div {
    let theme = cx.theme();
    let colors = theme.colors();
    let tokens = parla_tokens(theme);
    let (sunken, active) = (tokens.bg_sunken, colors.element_active);
    // (name width, [line widths], image) of each placeholder row, newest last.
    const SHAPES: [(f32, &[f32], bool); 3] = [
        (30.0, &[85.0, 60.0], false),
        (22.0, &[70.0], false),
        (26.0, &[90.0], true),
    ];
    let mut col = div()
        .debug_selector(move || key.into())
        .flex()
        .flex_col()
        .justify_end()
        .size_full()
        .px(metrics::SPACE_7)
        .py(metrics::SPACE_6)
        // The board uses 18 px; 20 (SPACE_7) is the nearest scale step.
        .gap(metrics::SPACE_7);
    for (name, lines, image) in SHAPES.iter().take(rows.min(SHAPES.len())) {
        let mut text = div()
            .flex()
            .flex_col()
            .flex_1()
            .gap(metrics::SPACE_4)
            .child(bar(*name, metrics::SPACE_5, sunken, active));
        for w in *lines {
            text = text.child(bar(*w, metrics::SPACE_5, sunken, active));
        }
        if *image {
            text = text.child(shimmer(
                div()
                    .debug_selector(|| "skeleton-image".into())
                    .w(metrics::LAYOUT_SKELETON_IMAGE_WIDTH)
                    .h(metrics::LAYOUT_SKELETON_IMAGE_HEIGHT),
                metrics::RADIUS_MD,
                sunken,
                active,
            ));
        }
        col = col.child(
            div()
                .flex()
                .gap(metrics::SPACE_5)
                .child(shimmer(
                    div().flex_none().size(metrics::LAYOUT_MSG_AVATAR),
                    metrics::RADIUS_AVATAR,
                    sunken,
                    active,
                ))
                .child(text),
        );
    }
    col.child(
        div()
            .flex()
            .items_center()
            .gap(metrics::SPACE_4)
            .text_size(metrics::FONT_SIZE_XS)
            .text_color(tokens.text_subtle)
            .child(ring(colors.border_strong, tokens.signal))
            .child(label),
    )
}

/// The accessibility role of [`load_error`]: an alert, so a screen reader
/// announces the failure when it appears.
pub const LOAD_ERROR_ROLE: gpui::Role = gpui::Role::Alert;

/// What failed, one muted hint and a Retry button (a keyboard tab stop with
/// the focus ring) that runs `retry` on `host`. The block is an assertive
/// alert named by `title` and described by `hint`, so both are announced.
pub fn load_error<T: 'static>(
    key: &'static str,
    id: &'static str,
    title: String,
    hint: String,
    retry_label: String,
    cx: &mut Context<T>,
    retry: impl Fn(&mut T, &mut gpui::Window, &mut Context<T>) + 'static,
) -> AnyElement {
    let colors = *cx.theme().colors();
    let btn = on_activate(
        crate::controls::compact(
            button(id, retry_label, ButtonKind::Primary, true, &colors)
                .debug_selector(move || id.into()),
        ),
        cx,
        retry,
    );
    let name = gpui::SharedString::from(title.clone());
    let description = gpui::SharedString::from(hint.clone());
    crate::controls::empty_state(title, hint, &colors)
        .id(key)
        .debug_selector(move || key.into())
        .role(LOAD_ERROR_ROLE)
        .aria_label(name)
        .aria_description(description)
        .a11y_synthetic_children(crate::a11y::assertive_live_region)
        .size_full()
        .justify_center()
        .py_0()
        .gap(metrics::SPACE_4)
        .child(div().mt(metrics::SPACE_4).child(btn))
        .into_any_element()
}

/// A pane that cannot show its content and a retry would not help: the same
/// alert as [`load_error`] without the button.
pub fn load_notice<T: 'static>(
    key: &'static str,
    title: String,
    hint: String,
    cx: &mut Context<T>,
) -> AnyElement {
    let colors = *cx.theme().colors();
    let name = gpui::SharedString::from(title.clone());
    let description = gpui::SharedString::from(hint.clone());
    crate::controls::empty_state(title, hint, &colors)
        .id(key)
        .debug_selector(move || key.into())
        .role(LOAD_ERROR_ROLE)
        .aria_label(name)
        .aria_description(description)
        .a11y_synthetic_children(crate::a11y::assertive_live_region)
        .size_full()
        .justify_center()
        .py_0()
        .into_any_element()
}
