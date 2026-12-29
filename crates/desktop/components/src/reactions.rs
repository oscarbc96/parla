//! Reaction pills: pure view-model helpers shared by the timeline and thread panel.

use domain::{EmojiRef, MessageId, Reaction};
use gpui::{
    AnimationExt as _, AnyElement, AnyView, App, Context, Div, Hsla, IntoElement, Render,
    SharedString, Window, div, prelude::*,
};
use themes::ActiveTheme;
use themes::metrics;
use themes::parla_tokens;

use crate::reaction_motion::{GhostFrame, PillFrame, RowFrame};

pub use domain::reactions::{
    MAX_TOOLTIP_NAMES, Pill, glyph, pill_label, pills_of, tooltip_for, tooltip_text,
};

/// Image of `r` when it is a custom emoji present in `custom`.
pub fn pill_image(custom: &[domain::CustomEmoji], r: &Reaction) -> Option<domain::ImageRef> {
    if r.emoji.unicode.is_some() {
        return None;
    }
    custom
        .iter()
        .find(|c| c.shortcode == r.emoji.shortcode)
        .map(|c| c.image.clone())
}

pub(crate) struct TextTooltip(pub SharedString);

impl Render for TextTooltip {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let colors = cx.theme().colors();
        let tip = div()
            .debug_selector(|| format!("tooltip-{}", self.0))
            .px_2()
            .py_1()
            .rounded(themes::metrics::radius_sm())
            .text_size(themes::metrics::text_xs())
            .bg(colors.elevated_surface_background)
            .text_color(colors.text)
            .border_1()
            .border_color(colors.border)
            .child(self.0.clone());
        if crate::motion::still(cx) {
            tip.into_any_element()
        } else {
            tip.with_animation("tooltip-in", crate::motion::fade_in(), |tip, t| {
                tip.opacity(t)
            })
            .into_any_element()
        }
    }
}

/// [`tooltip_view`] whose text is built only when the tooltip opens: for
/// chrome drawn every frame (the rail), where building the text costs
/// allocations on each redraw.
pub fn tooltip_lazy(
    text: impl Fn(&App) -> String + 'static,
) -> impl Fn(&mut Window, &mut App) -> AnyView + 'static {
    move |_, cx| {
        let t = text(cx);
        gpui::AppContext::new(cx, |_| TextTooltip(t.into())).into()
    }
}

/// [`tooltip_view`] for a label already held as a [`SharedString`]: building
/// it copies nothing.
pub fn tooltip_shared(text: SharedString) -> impl Fn(&mut Window, &mut App) -> AnyView + 'static {
    move |_, cx| cx.new(|_| TextTooltip(text.clone())).into()
}

pub fn tooltip_view(text: String) -> impl Fn(&mut Window, &mut App) -> AnyView + 'static {
    move |_, cx| cx.new(|_| TextTooltip(text.clone().into())).into()
}

/// Colours of a pill (background, edge, text): highlighted, with the soft
/// accent text, when the current user reacted; otherwise the surface ground
/// with muted text (the Main board's `.react`).
pub(crate) fn pill_colors(cx: &App, me: bool) -> (gpui::Hsla, gpui::Hsla, Option<gpui::Hsla>) {
    let theme = cx.theme();
    let colors = theme.colors();
    if me {
        (
            colors.accent_soft,
            colors.element_background,
            Some(parla_tokens(theme).accent_soft_text),
        )
    } else {
        (
            colors.surface_background,
            colors.border,
            Some(colors.text_muted),
        )
    }
}

type Toggle<V> = fn(&mut V, MessageId, EmojiRef, &mut Context<V>);
/// Tooltip text of a pill's `users`, read from the view when the tooltip opens.
pub(crate) type Names<V> = fn(&V, &[domain::UserId], &App) -> String;
type Add<V> = fn(&mut V, MessageId, &mut Window, &mut Context<V>);

// design: allow return type, not a colour literal; mixes two theme colours
fn mix(from: Hsla, to: Hsla, t: f32) -> Hsla {
    let (a, b) = (
        themes::color::hsla_to_rgba(from),
        themes::color::hsla_to_rgba(to),
    );
    let at = |a: f32, b: f32| a + (b - a) * t;
    themes::color::rgb_to_hsla(gpui::Rgba {
        r: at(a.r, b.r),
        g: at(a.g, b.g),
        b: at(a.b, b.b),
        a: at(a.a, b.a),
    })
}

/// The pill's box at `scale` of its size, in the colours `(ground, edge, text)`.
fn pill_frame(scale: f32, (bg, edge, text): (Hsla, Hsla, Option<Hsla>)) -> Div {
    div()
        .flex_none()
        .h(metrics::ruled_rows(metrics::SPACE_8, &[metrics::font_size_xs()], 2) * scale)
        .px(metrics::SPACE_4 * scale)
        .flex()
        .items_center()
        .rounded(metrics::radius_full())
        .border_1()
        .border_color(edge)
        .bg(bg)
        .when_some(text, |d, c| d.text_color(c))
        .text_size(metrics::font_size_xs() * scale)
        .font_weight(metrics::font_weight_semibold())
}

/// Emoji and count. While the count changes the old one fades out over the new
/// one, which rises into place; the emoji holds still.
fn pill_content(p: &Pill, change: Option<(u32, f32)>, cx: &App) -> AnyElement {
    let image = match (&p.image, media::has_image_cache(cx)) {
        (Some(image), true) => Some(image),
        _ => None,
    };
    let text: AnyElement = match change {
        None if image.is_some() => div().child(p.count.to_string()).into_any_element(),
        None => div().child(p.label.clone()).into_any_element(),
        Some((from, t)) => {
            let shortcode = p.emoji.shortcode.clone();
            let still = image.is_none().then(|| {
                let shortcode = shortcode.clone();
                div()
                    .debug_selector(move || format!("reaction-glyph-{shortcode}"))
                    .child(format!("{} ", glyph(&p.emoji)))
            });
            let count = div()
                .relative()
                .child(
                    div()
                        .relative()
                        .top(metrics::SPACE_2 * (1.0 - t))
                        .opacity(t)
                        .child(p.count.to_string()),
                )
                .child(
                    div()
                        .debug_selector(move || format!("reaction-count-old-{shortcode}"))
                        .absolute()
                        .top_0()
                        .left_0()
                        .opacity(1.0 - t)
                        .child(from.to_string()),
                );
            div()
                .flex()
                .items_center()
                .children(still)
                .child(count)
                .into_any_element()
        }
    };
    match image {
        Some(image) => div()
            .flex()
            .items_center()
            .gap_1()
            .child(media::emoji_hook(image, &p.emoji.shortcode))
            .child(text)
            .into_any_element(),
        None => text,
    }
}

/// A pill that reached 0: it fades and narrows out, and takes no input.
fn ghost_pill(g: &GhostFrame, cx: &App) -> Div {
    let r = &g.reaction;
    let pill = Pill {
        emoji: r.emoji.clone(),
        label: pill_label(r),
        me: r.me,
        users: r.users.clone(),
        image: g.image.clone(),
        count: r.count,
    };
    let shortcode = r.emoji.shortcode.clone();
    let left = (1.0 - g.out).clamp(0.05, 1.0);
    pill_frame(1.0, pill_colors(cx, r.me))
        .debug_selector(move || format!("reaction-out-{shortcode}"))
        .px(metrics::SPACE_4 * left)
        .text_size(metrics::font_size_xs() * left)
        // Also takes back the row's gap, so the neighbours do not jump.
        .ml(-metrics::SPACE_2 * (1.0 - left))
        .overflow_hidden()
        .opacity(left)
        .child(pill_content(&pill, None, cx))
}

/// A wrapped row of pills (plus an optional "+" button) for message `id`.
/// `key` makes element ids unique per row. `motion` is where its moving pills
/// are.
#[allow(clippy::too_many_arguments)]
pub(crate) fn pills_row<V: 'static>(
    key: usize,
    id: &MessageId,
    pills: Vec<Pill>,
    cx: &mut Context<V>,
    toggle: Toggle<V>,
    add: Option<Add<V>>,
    names: Names<V>,
    motion: Option<RowFrame>,
) -> Div {
    let border = cx.theme().colors().border;
    let mut row = div()
        .flex()
        .flex_wrap()
        .gap_1()
        .pl(crate::message_row::body_indent())
        .pr(metrics::SPACE_7)
        .pb_1();
    let motion = motion.unwrap_or_default();
    let mut ghosts = motion.ghosts.iter().peekable();
    for (j, p) in pills.into_iter().enumerate() {
        while let Some(g) = ghosts.next_if(|g| g.index <= j) {
            row = row.child(ghost_pill(g, cx));
        }
        let still = PillFrame::default();
        let frame = motion
            .pills
            .iter()
            .find(|(e, _)| *e == p.emoji)
            .map_or(&still, |(_, f)| f);
        let mut colors = pill_colors(cx, p.me);
        let mut scale = frame.pop.map_or(1.0, |t| 0.6 + 0.4 * t);
        if let Some(t) = frame.toggle {
            let (bg, edge, text) = pill_colors(cx, !p.me);
            colors = (
                mix(bg, colors.0, t),
                mix(edge, colors.1, t),
                text.zip(colors.2).map(|(a, b)| mix(a, b, t)),
            );
            scale *= 0.9 + 0.1 * t;
        }
        let (mid, emoji) = (id.clone(), p.emoji.clone());
        let shortcode = p.emoji.shortcode.clone();
        let pill = pill_frame(scale, colors)
            .id(("reaction-pill", key * 64 + j))
            .debug_selector(move || format!("reaction-{shortcode}"))
            .cursor_pointer()
            .child(pill_content(&p, frame.count, cx))
            .tooltip({
                let (view, users) = (cx.weak_entity(), p.users.clone());
                tooltip_lazy(move |cx| {
                    view.upgrade()
                        .map(|v| names(v.read(cx), &users, cx))
                        .unwrap_or_default()
                })
            })
            .on_click(
                cx.listener(move |this, _, _, cx| toggle(this, mid.clone(), emoji.clone(), cx)),
            );
        row = if scale == 1.0 {
            row.child(pill)
        } else {
            // A hidden full-size copy keeps the layout while the pill scales.
            row.child(
                div()
                    .relative()
                    .child(
                        pill_frame(1.0, colors)
                            .invisible()
                            .child(pill_content(&p, None, cx)),
                    )
                    .child(
                        div()
                            .absolute()
                            .inset_0()
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(pill),
                    ),
            )
        };
    }
    for g in ghosts {
        row = row.child(ghost_pill(g, cx));
    }
    if let Some(add) = add {
        let mid = id.clone();
        let label = t!(cx, "action-timeline-add-reaction").into_owned();
        row = row.child(
            div()
                .id(("reaction-add", key))
                .h(metrics::SPACE_8)
                .px(metrics::SPACE_4)
                .flex()
                .items_center()
                .cursor_pointer()
                .rounded(themes::metrics::radius_full())
                .border_1()
                .border_color(border)
                .role(gpui::Role::Button)
                .aria_label(label)
                .tooltip(crate::reactions::tooltip_lazy(|cx| {
                    t!(cx, "action-timeline-add-reaction").into_owned()
                }))
                .child(
                    crate::icon::Icon::new(crate::icon::IconName::Smile)
                        .size(metrics::ICON_SIZE_SM)
                        .color(cx.theme().colors().text_muted),
                )
                .on_click(
                    cx.listener(move |this, _, window, cx| add(this, mid.clone(), window, cx)),
                ),
        );
    }
    row
}

#[cfg(test)]
mod tests {
    use super::*;
    use domain::test_support::{member, msg, uid};
    use i18n::Localizer;

    fn localizer() -> Localizer {
        let pref = i18n::LocalePref::Code("en".parse().expect("tag"));
        Localizer::new(
            i18n::chain(&pref, &[], i18n::LocaleSet::embedded()),
            &[crate::catalog()],
        )
        .expect("catalogs build")
    }

    fn message() -> domain::Message {
        let mut m = msg("C1", "1000.000001", "hi");
        m.reactions = std::sync::Arc::from(vec![Reaction {
            emoji: EmojiRef {
                shortcode: "thumbsup".into(),
                unicode: Some("\u{1F44D}".into()),
                skin_tone: None,
            },
            count: 2,
            users: std::sync::Arc::from(vec![uid("u1"), uid("u2")]),
            me: false,
        }]);
        m
    }

    #[test]
    fn pills_keep_the_reacting_users_and_tooltip_names_them() {
        let m = message();
        let pills = pills_of(&m, |_| None);
        assert_eq!(pills.len(), 1);
        assert_eq!(pills[0].users.len(), 2);
        let bob = member("u2", "Bob");
        let text = tooltip_for(
            &pills[0].users,
            |u| (u == &uid("u2")).then_some(&bob),
            &localizer(),
        );
        assert!(text.contains("Bob"), "{text}");
    }
}
