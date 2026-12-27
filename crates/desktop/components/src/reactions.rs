//! Reaction pills: pure view-model helpers shared by the timeline and thread panel.

use domain::{EmojiRef, MessageId, Reaction};
use gpui::{
    AnimationExt as _, AnyView, App, Context, Div, IntoElement, Render, SharedString, Window, div,
    prelude::*,
};
use themes::ActiveTheme;
use themes::parla_tokens;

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
            .rounded_md()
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

/// A wrapped row of pills (plus an optional "+" button) for message `id`.
/// `key` makes element ids unique per row.
pub(crate) fn pills_row<V: 'static>(
    key: usize,
    id: &MessageId,
    pills: Vec<Pill>,
    cx: &mut Context<V>,
    toggle: Toggle<V>,
    add: Option<Add<V>>,
    names: Names<V>,
) -> Div {
    let border = cx.theme().colors().border;
    let mut row = div()
        .flex()
        .flex_wrap()
        .gap_1()
        .pl(crate::message_row::body_indent())
        .pr(themes::metrics::SPACE_7)
        .pb_1();
    for (j, p) in pills.into_iter().enumerate() {
        let (bg, edge, text) = pill_colors(cx, p.me);
        let (mid, emoji) = (id.clone(), p.emoji.clone());
        row = row.child(
            div()
                .id(("reaction-pill", key * 64 + j))
                .debug_selector(|| format!("reaction-{}", p.emoji.shortcode))
                .h(themes::metrics::ruled_rows(
                    themes::metrics::SPACE_8,
                    &[themes::metrics::font_size_xs()],
                    2,
                ))
                .px(themes::metrics::SPACE_4)
                .flex()
                .items_center()
                .cursor_pointer()
                .rounded_full()
                .border_1()
                .border_color(edge)
                .bg(bg)
                .when_some(text, |d, c| d.text_color(c))
                .text_size(themes::metrics::font_size_xs())
                .font_weight(themes::metrics::font_weight_semibold())
                .child(match (&p.image, media::has_image_cache(cx)) {
                    (Some(image), true) => div()
                        .flex()
                        .items_center()
                        .gap_1()
                        .child(media::emoji_hook(image, &p.emoji.shortcode))
                        .child(p.count.to_string())
                        .into_any_element(),
                    _ => div().child(p.label.clone()).into_any_element(),
                })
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
                ),
        );
    }
    if let Some(add) = add {
        let mid = id.clone();
        let label = t!(cx, "action-timeline-add-reaction").into_owned();
        row = row.child(
            div()
                .id(("reaction-add", key))
                .h(themes::metrics::SPACE_8)
                .px(themes::metrics::SPACE_4)
                .flex()
                .items_center()
                .cursor_pointer()
                .rounded_full()
                .border_1()
                .border_color(border)
                .role(gpui::Role::Button)
                .aria_label(label)
                .tooltip(crate::reactions::tooltip_lazy(|cx| {
                    t!(cx, "action-timeline-add-reaction").into_owned()
                }))
                .child(
                    crate::icon::Icon::new(crate::icon::IconName::Smile)
                        .size(themes::metrics::ICON_SIZE_SM)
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
