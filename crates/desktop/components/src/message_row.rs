//! One message row of the timeline: pure view-model plus its element.

use domain::{DeliveryState, ImageRef, Member, Message, MessageTs};
use gpui::{AnyElement, Hsla, IntoElement, Pixels, SharedString, div, prelude::*, relative};
use i18n::Localizer;
use jiff::{Timestamp, tz::TimeZone};
use settings::{Clock, Density};
use themes::{Theme, parla_tokens};

use crate::rich_text::RichColors;

pub use domain::timeline::{
    GROUP_WINDOW_SECS, PREVIEW_CHARS, continues, headerless, preview_text, secs,
};

/// The accessible name of a message row (see [`domain::timeline::row_name`]): the
/// author or the notice text, shared, not copied.
pub use domain::timeline::row_name;

pub use domain::timeline::{format_date_time, format_time, group_flags, hour_cycle};

/// The time of a thread's root: the time alone for today, and the day before it
/// ("Yesterday 17:05") for older roots (board Thread and PopoutThread).
pub fn format_day_time(
    ts: &MessageTs,
    clock: Clock,
    tz: &TimeZone,
    now: Timestamp,
    l: &Localizer,
) -> String {
    let Some(s) = secs(ts) else {
        return String::new();
    };
    let time = format_time(ts, clock, tz, l);
    match crate::timeline_dividers::day_label(s, tz, now.as_second()) {
        Some(crate::timeline_dividers::DayLabel::Today) | None => time,
        Some(day) => format!(
            "{} {}",
            crate::timeline_dividers::day_text(day, tz, l),
            time
        ),
    }
}

/// One short, read-only line for a message: an "All unreads" preview or a
/// search hit in context.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PreviewLine {
    pub id: domain::MessageId,
    pub author: SharedString,
    /// The author's picture (initials while it loads and when there is none).
    pub avatar: Option<ImageRef>,
    pub time: SharedString,
    pub text: SharedString,
    /// The message mentions the user (drawn on the mention ground).
    pub mention: bool,
}

/// A [`PreviewLine`] for `m`: author from the directory, time in `tz`.
pub fn preview_line(
    m: &Message,
    author: Option<&Member>,
    parser: &dyn domain::ContentParser,
    clock: Clock,
    tz: &TimeZone,
    l: &Localizer,
    groups: &domain::UserGroups,
) -> PreviewLine {
    PreviewLine {
        id: m.id.clone(),
        author: author_name(author, l),
        avatar: author.and_then(|m| {
            m.avatar_for(themes::metrics::LAYOUT_MSG_AVATAR.as_f32())
                .cloned()
        }),
        time: format_time(&m.id.ts, clock, tz, l).into(),
        text: preview_text(parser, m, groups).into(),
        mention: false,
    }
}

/// Best available display name for an author (see [`domain::timeline::author_name`]).
pub fn author_name(member: Option<&Member>, l: &Localizer) -> SharedString {
    domain::timeline::author_name(member, l).into()
}

pub use domain::timeline::user_name;

/// What a click on the author's name does.
pub type AuthorClick = std::rc::Rc<dyn Fn(&mut gpui::Window, &mut gpui::App)>;

/// What a failed-send action does.
pub type FailedHandler = std::rc::Rc<dyn Fn(&mut gpui::Window, &mut gpui::App)>;

/// The actions under a message that could not be sent: Retry re-queues it,
/// Delete discards the outbox item, Copy text puts the text on the clipboard.
#[derive(Clone)]
pub struct FailedActions {
    /// Unique among the rows on screen (the message's timestamp).
    pub key: SharedString,
    pub retry: FailedHandler,
    pub delete: FailedHandler,
    pub copy: FailedHandler,
    /// The text was just copied: the Copy text action says "Copied"
    /// (`copy_feedback`; the host reads it when it builds the actions).
    pub copied: bool,
}

/// The Retry, Delete and Copy text actions of the failed message `m`: Retry
/// and Delete go through `retry` and `discard` with its client id, Copy puts
/// its text on the clipboard. `None` when `m` has not failed or has no client
/// id (it was never an outbox item).
pub fn failed_actions_for(
    m: &Message,
    retry: impl Fn(domain::ClientMsgId, &mut gpui::App) + 'static,
    discard: impl Fn(domain::ClientMsgId, &mut gpui::App) + 'static,
    cx: &gpui::App,
) -> Option<FailedActions> {
    if !matches!(m.state, DeliveryState::Failed(_)) {
        return None;
    }
    let id = m.client_msg_id.clone()?;
    let text = m.text.to_string();
    let retry_id = id.clone();
    let copy_key = SharedString::from(format!("failed-copy-{}", m.id.ts.0));
    Some(FailedActions {
        copied: crate::copy_feedback::is_copied(&copy_key, cx),
        key: SharedString::from(m.id.ts.0.clone()),
        retry: std::rc::Rc::new(move |_, cx| retry(retry_id.clone(), cx)),
        delete: std::rc::Rc::new(move |_, cx| discard(id.clone(), cx)),
        copy: std::rc::Rc::new(move |_, cx| {
            crate::copy_feedback::copy(
                copy_key.clone(),
                gpui::ClipboardItem::new_string(text.clone()),
                cx,
            )
        }),
    })
}

/// Makes the author's name a target: a click runs `on_click`.
#[derive(Clone)]
pub struct AuthorLink {
    /// Unique among the rows on screen (the message's timestamp).
    pub key: SharedString,
    pub on_click: AuthorClick,
}

pub struct MessageRow {
    pub author: SharedString,
    /// The author's status emoji (a glyph), shown after the name.
    pub status: Option<SharedString>,
    /// The author is from another organisation: its name, or "External"
    /// (see `external::org_label`), muted after the name.
    pub org: Option<SharedString>,
    /// The author is an app or bot: the name carries the APP tag.
    pub is_bot: bool,
    pub author_link: Option<AuthorLink>,
    pub time: SharedString,
    pub text: SharedString,
    /// Rendered rich body; replaces `text` when set.
    pub rich: Option<AnyElement>,
    pub state: DeliveryState,
    /// A pending message that waits for the connection: shows "Queued".
    pub queued: bool,
    /// Actions of a failed message; without them the row only says "Not sent".
    pub failed_actions: Option<FailedActions>,
    pub grouped: bool,
    pub selected: bool,
    /// The composer is editing this message: an "Editing" chip by the name
    /// (board MessageStates; the host paints the row's accent-soft ground).
    pub editing: bool,
    /// The ground under the row, for compositing a dimmed pending avatar.
    pub ground: Hsla,
    pub density: Density,
    /// `messages.show_avatars`; off keeps the indent and leaves the avatar out.
    pub show_avatar: bool,
    /// The author's picture; initials until it loads and when it has none.
    pub avatar: Option<ImageRef>,
    /// The author is a bot or app: without a picture its avatar is a mark on the
    /// soft accent, not initials (board AppMessagesDrafts).
    pub bot: bool,
    /// The row's horizontal inset (the timeline's 20 px or a thread's 16 px).
    pub inset: Pixels,
    /// Vertical padding override for this row (a popped-out thread's root).
    pub pad_y: Option<Pixels>,
    /// The full date and time of a hovered row: a grouped one shows its
    /// short time in the avatar gutter, with this as its tooltip. `None`
    /// (every row the pointer is not on) draws nothing.
    pub gutter_tip: Option<SharedString>,
    /// The "Not sent" line while it fades in; `None` once it is there.
    pub failed_opacity: Option<f32>,
}

/// Left inset of everything under the author line: row padding, avatar, gap.
pub fn body_indent() -> Pixels {
    themes::metrics::SPACE_7 + themes::metrics::LAYOUT_MSG_AVATAR + themes::metrics::SPACE_5
}

/// The avatar: the picture once loaded, else initials on a colour derived from
/// the name, in a rounded square.
pub fn avatar(name: &str, theme: &Theme, image: Option<&ImageRef>) -> AnyElement {
    avatar_shared(SharedString::from(name.to_string()), theme, image)
}

/// [`avatar`] for a caller that holds the name as a `SharedString`: the name
/// is shared, not copied (a row draws its avatar every frame).
pub fn avatar_shared(name: SharedString, theme: &Theme, image: Option<&ImageRef>) -> AnyElement {
    avatar_dimmed(name, theme, image, 1.0, theme.colors().editor_background)
}

/// The avatar of a bot or app author with no picture: a server mark on the soft accent ground,
/// not initials (board AppMessagesDrafts). Sized like a message avatar.
pub fn app_avatar(name: &str, theme: &Theme) -> AnyElement {
    let tokens = parla_tokens(theme);
    div()
        .id("app-avatar")
        .debug_selector(|| "message-avatar".into())
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .size(themes::metrics::LAYOUT_MSG_AVATAR)
        .rounded(themes::metrics::radius_avatar())
        .bg(theme.colors().accent_soft)
        .role(gpui::Role::Image)
        .aria_label(name.to_string())
        .child(
            crate::icon::Icon::new(crate::icon::IconName::Server)
                .size(themes::metrics::ICON_SIZE_LG)
                .color(tokens.accent_soft_text),
        )
        .into_any_element()
}

/// [`avatar`] at `size` (a `LAYOUT_*` avatar size); small ones use the XS type.
pub fn avatar_sized(
    name: &str,
    theme: &Theme,
    size: Pixels,
    image: Option<&ImageRef>,
) -> AnyElement {
    avatar_box(name, theme, size, image).into_any_element()
}

/// [`avatar_sized`] for a caller that keeps the name and its initials (see
/// [`crate::badge::initials_shared`]): nothing is built per frame.
pub fn avatar_sized_with(
    name: SharedString,
    initials: SharedString,
    theme: &Theme,
    size: Pixels,
    image: Option<&ImageRef>,
) -> AnyElement {
    avatar_box_with(
        name,
        initials,
        theme,
        size,
        image,
        1.0,
        theme.colors().editor_background,
    )
    .into_any_element()
}

/// [`avatar_sized`] with a presence dot on its bottom right corner, ringed in
/// `ring` (the ground it sits on). No dot when `presence` is unknown.
pub fn avatar_with_presence<D: Into<gpui::ElementId>>(
    name: &str,
    initials: SharedString,
    theme: &Theme,
    size: Pixels,
    presence: Option<bool>,
    dot: (D, gpui::Hsla),
    image: Option<&ImageRef>,
) -> gpui::Div {
    avatar_with_presence_shared(
        SharedString::from(name.to_string()),
        initials,
        theme,
        size,
        presence,
        dot,
        image,
        true,
    )
}

/// [`avatar_with_presence`] with the name already shared: a caller that keeps
/// the name as a `SharedString` copies nothing per frame. `named` makes the
/// picture an accessibility node with that name; the sidebar's rows ask for it
/// only while an assistive technology listens.
#[allow(clippy::too_many_arguments)]
pub fn avatar_with_presence_shared<D: Into<gpui::ElementId>>(
    name: SharedString,
    initials: SharedString,
    theme: &Theme,
    size: Pixels,
    presence: Option<bool>,
    (dot_id, ring): (D, gpui::Hsla),
    image: Option<&ImageRef>,
    named: bool,
) -> gpui::Div {
    let tokens = parla_tokens(theme);
    let ground = theme.colors().editor_background;
    let mut face = avatar_face(name, initials, theme, size, image, 1.0, ground);
    face.decorative = !named;
    let boxed = div().flex_none().size(size).child(face);
    boxed.relative().when_some(presence, |d, active| {
        d.child(
            // One element: the ring is a shadow spread around the dot.
            crate::sidebar::presence_dot(
                dot_id,
                active,
                tokens.presence_active,
                tokens.presence_away,
            )
            .absolute()
            .right(gpui::px(0.0))
            .bottom(gpui::px(0.0))
            .shadow(vec![crate::controls::ring_band(
                ring,
                themes::metrics::SPACE_1,
                false,
            )]),
        )
    })
}

fn avatar_box(name: &str, theme: &Theme, size: Pixels, image: Option<&ImageRef>) -> gpui::Div {
    avatar_box_with(
        SharedString::from(name.to_string()),
        crate::badge::initials_shared(name),
        theme,
        size,
        image,
        1.0,
        theme.colors().editor_background,
    )
}

/// [`avatar`] dimmed to `strength`: the fill, the picture, the edge and the
/// initials are composited over `ground` at that strength. Main faded the
/// whole avatar as one image, which left its initials white on the pale fill
/// in light and grey in dark; element opacity would fade them over the
/// already-faded fill instead.
fn avatar_dimmed(
    name: SharedString,
    theme: &Theme,
    image: Option<&ImageRef>,
    strength: f32,
    ground: gpui::Hsla,
) -> AnyElement {
    let initials = crate::badge::initials_shared(&name);
    avatar_box_with(
        name,
        initials,
        theme,
        themes::metrics::LAYOUT_MSG_AVATAR,
        image,
        strength,
        ground,
    )
    .debug_selector(|| "message-avatar".into())
    .into_any_element()
}

/// The corner radius of an avatar of side `size`.
fn avatar_radius(size: Pixels) -> Pixels {
    if size >= themes::metrics::LAYOUT_AVATAR_LG {
        themes::metrics::radius_xl()
    } else if size >= themes::metrics::LAYOUT_AVATAR_CARD {
        themes::metrics::radius_lg()
    } else if size < themes::metrics::LAYOUT_AVATAR_XS {
        // The 18 px conversation avatar on the sidebar.
        themes::metrics::radius_2xs()
    } else {
        themes::metrics::radius_avatar()
    }
}

/// The initials' type size for an avatar of side `size`: the sidebar's 18 px
/// avatar needs a smaller face than a message row's, or the letters clip.
fn avatar_font(size: Pixels) -> Pixels {
    if size >= themes::metrics::LAYOUT_PROFILE_COVER {
        // The profile cover's initials.
        themes::metrics::font_size_6xl()
    } else if size <= themes::metrics::LAYOUT_AVATAR_THREAD {
        themes::metrics::font_size_3xs()
    } else if size < themes::metrics::LAYOUT_MSG_AVATAR {
        themes::metrics::font_size_xs()
    } else if size >= themes::metrics::LAYOUT_AVATAR_LG {
        themes::metrics::font_size_3xl()
    } else if size >= themes::metrics::LAYOUT_AVATAR_CARD {
        themes::metrics::font_size_2xl()
    } else {
        themes::metrics::font_size_sm()
    }
}

/// [`avatar_box`] with its letters given (a caller that keeps them). The box
/// has the avatar's size; its face is the picture or the initials.
fn avatar_box_with(
    name: SharedString,
    initials: SharedString,
    theme: &Theme,
    size: Pixels,
    image: Option<&ImageRef>,
    strength: f32,
    ground: gpui::Hsla,
) -> gpui::Div {
    div().flex_none().size(size).child(avatar_face(
        name, initials, theme, size, image, strength, ground,
    ))
}

fn avatar_face(
    name: SharedString,
    initials: SharedString,
    theme: &Theme,
    size: Pixels,
    image: Option<&ImageRef>,
    strength: f32,
    ground: gpui::Hsla,
) -> AvatarFace {
    let fill = themes::avatar_fill(crate::badge::hue(&name), theme);
    AvatarFace {
        name,
        initials,
        size,
        image: image.cloned(),
        fill,
        text: parla_tokens(theme).avatar_text,
        edge: parla_tokens(theme).border_subtle,
        strength,
        ground,
        decorative: false,
    }
}

/// [`avatar_sized_with`] inside a control that already has its own name: the
/// picture is no accessibility node, so a stack of them shares no element id.
pub(crate) fn avatar_decorative(
    name: SharedString,
    initials: SharedString,
    theme: &Theme,
    size: Pixels,
    image: Option<&ImageRef>,
) -> AnyElement {
    let ground = theme.colors().editor_background;
    let mut face = avatar_face(name, initials, theme, size, image, 1.0, ground);
    face.decorative = true;
    div().flex_none().size(size).child(face).into_any_element()
}

/// The face's accessibility node: an image named after the person.
fn named_face(face: gpui::Div, name: SharedString, decorative: bool) -> AnyElement {
    if decorative {
        return face.into_any_element();
    }
    face.id("avatar")
        .role(gpui::Role::Image)
        .aria_label(name)
        .into_any_element()
}

/// What an avatar shows. Initials on the name's colour always draw first and
/// stay while the picture loads, when it fails and when there is none; the
/// picture comes from the shared [`media::ImageCache`] (decoded at the
/// display size, fetched once, only when the avatar is rendered).
#[derive(IntoElement)]
struct AvatarFace {
    /// The person's name, the picture's accessible name.
    name: SharedString,
    initials: SharedString,
    size: Pixels,
    image: Option<ImageRef>,
    fill: gpui::Hsla,
    text: gpui::Hsla,
    /// The 1 px edge drawn over a picture, so a light photo keeps its shape.
    edge: gpui::Hsla,
    /// Strength of the fill, the picture and the edge; the initials are
    /// composited over `ground` at the same strength, as main's group opacity
    /// drew them (white on the pale fill in light, grey in dark).
    strength: f32,
    /// What the avatar is drawn over (the row's ground).
    ground: gpui::Hsla,
    /// No accessibility node (see [`avatar_decorative`]).
    decorative: bool,
}

impl RenderOnce for AvatarFace {
    fn render(self, window: &mut gpui::Window, cx: &mut gpui::App) -> impl IntoElement {
        let radius = avatar_radius(self.size);
        let fade = |colour: gpui::Hsla| {
            if self.strength < 1.0 {
                themes::color::faded(colour, self.ground, self.strength)
            } else {
                colour
            }
        };
        let loaded = match &self.image {
            Some(src) => {
                let scale = window.scale_factor();
                let boxed = gpui::size(self.size, self.size);
                let win = Some(window.window_handle().window_id());
                match media::with_image_cache(win, cx, |c, cx| c.get(src, boxed, scale, cx)) {
                    Some(media::ImageState::Ready(image)) => Some(image),
                    _ => None,
                }
            }
            None => None,
        };
        if let Some(image) = loaded {
            let face = div()
                .relative()
                .size_full()
                .rounded(radius)
                .overflow_hidden()
                .child(
                    // overflow_hidden clips to a rectangle: round the picture
                    // itself so its corners stay inside the rounded edge.
                    gpui::img(image)
                        .debug_selector(|| "avatar-image".into())
                        .rounded(radius)
                        .object_fit(gpui::ObjectFit::Cover)
                        .size_full()
                        .when(self.strength < 1.0, |img| img.opacity(self.strength)),
                )
                .child(
                    div()
                        .absolute()
                        .top(themes::metrics::SPACE_0)
                        .left(themes::metrics::SPACE_0)
                        .size_full()
                        .rounded(radius)
                        .border(themes::metrics::border_width_hairline())
                        .border_color(fade(self.edge)),
                );
            return named_face(face, self.name, self.decorative);
        }
        let font = avatar_font(self.size);
        let face = div()
            .debug_selector(|| "avatar-initials".into())
            .flex()
            .items_center()
            .justify_center()
            .size_full()
            .rounded(radius)
            .bg(fade(self.fill))
            .text_color(fade(self.text))
            .text_size(font)
            .font_weight(themes::metrics::font_weight_bold())
            .child(self.initials);
        named_face(face, self.name, self.decorative)
    }
}

/// Strength of a row's colours: only a plain pending row is dimmed. A queued
/// row stays at full strength so its "Queued" label keeps AA contrast.
pub fn row_opacity(state: &DeliveryState, queued: bool) -> f32 {
    if *state == DeliveryState::Pending && !queued {
        0.5
    } else {
        1.0
    }
}

/// [`row_opacity`] with the theme's own strength for a pending row.
pub fn row_strength(state: &DeliveryState, queued: bool, pending: Option<f32>) -> f32 {
    let strength = row_opacity(state, queued);
    if strength < 1.0 {
        pending.unwrap_or(strength)
    } else {
        strength
    }
}

/// The rich text colours for a row: a pending row's own colours (links,
/// mentions, code chips, card grounds) composited over its `ground`, since the
/// inherited text colour cannot dim what the rich text paints itself. Queued
/// and delivered rows keep them at full strength.
pub fn rich_colors(
    colors: RichColors,
    state: &DeliveryState,
    queued: bool,
    ground: Hsla,
) -> RichColors {
    let strength = row_strength(state, queued, colors.pending);
    if strength < 1.0 {
        colors.faded(strength, ground)
    } else {
        colors
    }
}

/// Colour of the "Queued" label and its clock: the subtle text (board
/// MessageStates `.st t-subtle`), which meets 4.5:1 on the app, surface and
/// editor grounds in both built-in themes.
pub fn queued_color(theme: &Theme) -> gpui::Hsla {
    parla_tokens(theme).text_subtle
}

fn queued_label(theme: &Theme, l: &Localizer) -> impl IntoElement {
    let color = queued_color(theme);
    div()
        .debug_selector(|| "message-queued".into())
        .flex()
        .items_center()
        .gap(themes::metrics::SPACE_3)
        .text_size(themes::metrics::font_size_xs())
        .font_weight(themes::metrics::font_weight_semibold())
        .text_color(color)
        .child(
            div().debug_selector(|| "message-queued-icon".into()).child(
                crate::icon::Icon::new(crate::icon::IconName::Clock)
                    .size(themes::metrics::ICON_SIZE_SM)
                    .color(color),
            ),
        )
        .child(t!(l, "message-queued").into_owned())
}

/// The author's status glyph beside the name. A monochrome status mark (✔ ☎
/// ♥) takes the row's full-strength text colour, so the element opacity dims
/// each glyph once: the inherited colour is already faded for a pending row.
/// Colour emoji ignore the text colour and dim through the opacity alone.
fn status_glyph(glyph: SharedString, alpha: f32, colors: &themes::ThemeColors) -> gpui::Div {
    div()
        .debug_selector(|| "message-row-status".into())
        .text_size(themes::metrics::text_sm())
        .text_color(colors.text)
        .when(alpha < 1.0, |d| d.opacity(alpha))
        .child(glyph)
}

/// The APP tag after an app or bot author's name (AppMessagesDrafts board).
/// Letter spacing waits for GPUI's text layout.
fn app_tag(theme: &Theme, l: &Localizer) -> AnyElement {
    let colors = theme.colors();
    div()
        .debug_selector(|| "message-app-tag".into())
        .flex()
        .flex_none()
        .items_center()
        .h(themes::metrics::scaled_box(
            themes::metrics::SPACE_6,
            themes::FontSize::Xs3,
        ))
        .px(themes::metrics::SPACE_2)
        .rounded(themes::metrics::radius_xs())
        .bg(colors.element_active)
        .text_color(colors.text_muted)
        .text_size(themes::metrics::font_size_3xs())
        .font_weight(themes::metrics::font_weight_bold())
        .child(t!(l, "message-app-tag").into_owned())
        .into_any_element()
}

impl MessageRow {
    pub fn render(mut self, theme: &Theme, l: &Localizer) -> AnyElement {
        let colors = theme.colors();
        let tokens = parla_tokens(theme);
        let dimmed = self.state == DeliveryState::Pending;
        let queued = dimmed && self.queued;
        // Main faded a pending row as one image. GPUI Fast multiplies opacity
        // into every paint, so a dimmed row went pale on pale where a child
        // draws over another (the avatar's initials over its fill); dim the
        // colours instead, which paints each leaf once. The avatar composites
        // its fill and initials over the row's ground (see `avatar_dimmed`).
        let pending = theme.colors().opacity.pending;
        let alpha = row_strength(&self.state, self.queued, pending);
        let mut body = div().flex().flex_col().min_w_0();
        if !self.grouped {
            body = body.child(
                div()
                    .flex()
                    .gap(themes::metrics::SPACE_4)
                    .items_baseline()
                    .child(match self.author_link.take() {
                        Some(link) => {
                            let key = link.key.clone();
                            let on = link.on_click;
                            div()
                                // The timestamp key alone is unique among a row's siblings
                                // and costs no allocation per frame.
                                .id(key.clone())
                                .debug_selector(move || format!("message-author-{key}"))
                                .cursor_pointer()
                                .font_weight(themes::metrics::font_weight_bold())
                                .child(self.author.clone())
                                .on_click(move |_, w, cx| on(w, cx))
                                .into_any_element()
                        }
                        None => div()
                            .font_weight(themes::metrics::font_weight_bold())
                            .child(self.author.clone())
                            .into_any_element(),
                    })
                    .children(self.status.take().map(|e| status_glyph(e, alpha, colors)))
                    .children(self.org.take().map(|o| {
                        div()
                            .debug_selector(|| "message-row-org".into())
                            // A long organisation name gives way, not the author.
                            .min_w_0()
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .text_ellipsis()
                            .text_size(themes::metrics::font_size_xs())
                            .text_color(colors.text_muted.opacity(alpha))
                            .child(o)
                    }))
                    .when(self.is_bot, |d| d.child(app_tag(theme, l)))
                    .when(self.editing, |d| d.child(editing_chip(theme, l)))
                    .child(if queued {
                        queued_label(theme, l).into_any_element()
                    } else {
                        div()
                            .text_size(themes::metrics::font_size_xs())
                            .text_color(tokens.text_subtle.opacity(alpha))
                            .child(self.time.clone())
                            .into_any_element()
                    }),
            );
        }
        let body_el = match self.rich.take() {
            Some(el) => el,
            None => div().child(self.text.clone()).into_any_element(),
        };
        // A grouped row has no header, so its "Queued" label sits above the text.
        if queued && self.grouped {
            body = body.child(queued_label(theme, l));
        }
        if self.editing && self.grouped {
            body = body.child(div().flex().child(editing_chip(theme, l)));
        }
        body = body.child(body_el);
        if let DeliveryState::Failed(_) = &self.state {
            let strip = failed_strip(&self.state, self.failed_actions.take(), theme, l);
            body = body.child(match self.failed_opacity {
                Some(t) => div().opacity(t).child(strip).into_any_element(),
                None => strip,
            });
        }
        let pad = self.pad_y.unwrap_or(if self.grouped {
            crate::density::message_gap(self.density)
        } else {
            crate::density::message_pad(self.density)
        });
        let inset = self.inset;
        // Out of the flow, so nothing moves when it appears. A queued or
        // edited row puts a label above its first line, so it has none.
        let gutter = self
            .gutter_tip
            .take()
            .filter(|_| self.grouped && !queued && !self.editing)
            .map(|full| gutter_time(self.time.clone(), full, theme, alpha));
        // Block layout, avatar placed absolutely: a flex row costs more layout
        // work per row (allocation budget).
        div()
            .w_full()
            .relative()
            .pl(inset + themes::metrics::LAYOUT_MSG_AVATAR + themes::metrics::SPACE_5)
            .pr(inset)
            .py(pad)
            .text_size(themes::metrics::font_size_md())
            .line_height(relative(themes::metrics::line_height_message()))
            .text_color(colors.text.opacity(alpha))
            // The subtle selected surface, not the saturated sidebar accent:
            // the text and metadata keep their contrast in light and dark.
            .when(self.selected, |d| {
                d.bg(colors.element_selected.opacity(alpha))
            })
            .when(!self.grouped && self.show_avatar, |d| {
                d.child(div().absolute().left(inset).top(pad).child(
                    if self.bot && self.avatar.is_none() {
                        app_avatar(&self.author, theme)
                    } else if alpha < 1.0 {
                        avatar_dimmed(
                            self.author.clone(),
                            theme,
                            self.avatar.as_ref(),
                            alpha,
                            self.ground,
                        )
                    } else {
                        avatar_shared(self.author.clone(), theme, self.avatar.as_ref())
                    },
                ))
            })
            .when_some(gutter, |d, g| {
                d.child(
                    div()
                        .absolute()
                        .left(inset)
                        .top(pad)
                        .w(themes::metrics::LAYOUT_MSG_AVATAR)
                        .flex()
                        .justify_center()
                        .child(g),
                )
            })
            .child(body)
            .into_any_element()
    }
}

/// The short time of a grouped row, as tall as one line of its text so the two
/// line up.
fn gutter_time(time: SharedString, full: SharedString, theme: &Theme, alpha: f32) -> AnyElement {
    let line = themes::metrics::font_size_md() * themes::metrics::line_height_message();
    div()
        .id("message-gutter-time")
        .debug_selector(|| "message-gutter-time".into())
        .flex_none()
        .whitespace_nowrap()
        .h(line)
        .line_height(line)
        .text_size(themes::metrics::font_size_2xs())
        .text_color(theme.colors().text_muted.opacity(alpha))
        .aria_label(full.clone())
        .tooltip(crate::reactions::tooltip_shared(full))
        .child(time)
        .into_any_element()
}

/// One clickable action of the failed strip: a tab stop with the focus ring,
/// run by a click or Enter or Space.
fn failed_action(
    name: &str,
    key: &SharedString,
    label: String,
    handler: FailedHandler,
    theme: &Theme,
    live: Option<gpui::Stateful<gpui::Div>>,
) -> AnyElement {
    let colors = theme.colors();
    let selector = format!("message-failed-{name}-{key}");
    let el = div()
        .id(SharedString::from(selector.clone()))
        .debug_selector(move || selector)
        .px(themes::metrics::SPACE_1)
        .rounded(themes::metrics::radius_sm())
        .border(themes::metrics::border_width_hairline())
        .border_color(gpui::transparent_black())
        .text_size(themes::metrics::font_size_xs())
        .font_weight(themes::metrics::font_weight_semibold())
        .text_color(colors.text_accent)
        .cursor_pointer()
        .tab_stop(true)
        .focusable()
        .focus_visible(crate::controls::focus_style(colors))
        .child(label)
        .children(live);
    crate::controls::on_activate_app(el, move |w, cx| {
        cx.stop_propagation();
        handler(w, cx)
    })
    .into_any_element()
}

/// The strip under a message that could not be sent: "Not sent." and, when the
/// host wires them, Retry, Delete and Copy text.
fn failed_strip(
    state: &DeliveryState,
    actions: Option<FailedActions>,
    theme: &Theme,
    l: &Localizer,
) -> AnyElement {
    let tokens = parla_tokens(theme);
    let mut strip = div()
        .flex()
        .flex_wrap()
        .items_center()
        .self_start()
        .gap(themes::metrics::LAYOUT_MSG_PAD_COZY)
        .mt(themes::metrics::SPACE_3)
        .px(themes::metrics::SPACE_5)
        .py(themes::metrics::SPACE_3)
        .rounded(themes::metrics::radius_md())
        .bg(tokens.danger_soft)
        .child(
            div()
                .debug_selector(|| "message-not-sent-mark".to_string())
                .flex()
                .items_center()
                .gap(themes::metrics::LAYOUT_MSG_PAD_COZY)
                .text_size(themes::metrics::font_size_xs())
                .font_weight(themes::metrics::font_weight_semibold())
                .text_color(theme.status().error)
                .child(
                    crate::icon::Icon::new(crate::icon::IconName::Alert)
                        .size(themes::metrics::ICON_SIZE_BASE)
                        .color(theme.status().error),
                )
                .child(domain::timeline::not_sent_text(l).into_owned()),
        );
    // A send cut short by quitting may have gone through: warn before a retry.
    if let Some(note) = domain::timeline::failed_note(state, l) {
        strip = strip.child(
            div()
                .debug_selector(|| "message-failed-note".to_string())
                .text_size(themes::metrics::font_size_xs())
                .text_color(tokens.text_subtle)
                .child(note.into_owned()),
        );
    }
    if let Some(a) = actions {
        let dot = || {
            div()
                .text_size(themes::metrics::font_size_xs())
                .text_color(tokens.text_subtle)
                .child("\u{b7}")
        };
        strip = strip
            .child(failed_action(
                "retry",
                &a.key,
                t!(l, "message-retry").into_owned(),
                a.retry,
                theme,
                None,
            ))
            .child(dot())
            .child(failed_action(
                "delete",
                &a.key,
                t!(l, "message-delete").into_owned(),
                a.delete,
                theme,
                None,
            ))
            .child(dot())
            .child(failed_action(
                "copy",
                &a.key,
                if a.copied {
                    t!(l, "copy-feedback-copied").into_owned()
                } else {
                    t!(l, "message-copy-text").into_owned()
                },
                a.copy,
                theme,
                a.copied.then(|| crate::copy_feedback::live_region_for(l)),
            ));
    }
    strip.into_any_element()
}

/// The "Editing" chip by the author's name while the composer edits the
/// message (board MessageStates): accent-soft text on the accent-soft ground.
fn editing_chip(theme: &Theme, l: &i18n::Localizer) -> gpui::Div {
    let tokens = parla_tokens(theme);
    div()
        .debug_selector(|| "message-editing-chip".into())
        .flex_none()
        .px(themes::metrics::SPACE_3)
        .rounded(themes::metrics::radius_xs())
        .bg(theme.colors().accent_soft)
        .text_color(tokens.accent_soft_text)
        .text_size(themes::metrics::font_size_2xs())
        .font_weight(themes::metrics::font_weight_semibold())
        .child(t!(l, "message-editing").into_owned())
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::TestAppContext;

    fn en() -> i18n::Localizer {
        let pref = i18n::LocalePref::Code("en".parse().unwrap());
        i18n::Localizer::new(
            i18n::chain(&pref, &[], i18n::LocaleSet::embedded()),
            &[crate::catalog()],
        )
        .unwrap()
    }

    /// The thread's root carries the day with its time once it is not today
    /// (board Thread: "Yesterday 17:05").
    #[test]
    fn an_older_thread_root_carries_its_day() {
        // 2026-11-15 10:00 UTC, shown the next day.
        let ts = MessageTs(std::sync::Arc::from("1794736800.000001"));
        let tz = TimeZone::UTC;
        let now = Timestamp::from_second(1_794_826_800).unwrap();
        let out = format_day_time(&ts, Clock::H24, &tz, now, &en());
        assert!(out.starts_with("Yesterday "), "{out}");
        assert!(out.ends_with("10:00"), "{out}");
        // Today keeps the time alone.
        let today = Timestamp::from_second(1_794_741_600).unwrap();
        assert_eq!(format_day_time(&ts, Clock::H24, &tz, today, &en()), "10:00");
    }

    /// The sidebar's 18 px conversation avatar: its letters need a smaller
    /// face and a 5 px corner, not a message avatar's 13 px and 8 px.
    #[test]
    fn a_sidebar_avatar_uses_the_small_face_and_corner() {
        assert_eq!(
            avatar_font(themes::metrics::LAYOUT_AVATAR_2XS),
            themes::metrics::font_size_3xs()
        );
        assert_eq!(
            avatar_radius(themes::metrics::LAYOUT_AVATAR_2XS),
            themes::metrics::radius_2xs()
        );
        // A message avatar keeps its own face and corner.
        assert_eq!(
            avatar_font(themes::metrics::LAYOUT_MSG_AVATAR),
            themes::metrics::font_size_sm()
        );
        assert_eq!(
            avatar_radius(themes::metrics::LAYOUT_MSG_AVATAR),
            themes::metrics::radius_avatar()
        );
    }

    /// The row paints one element opacity over a status glyph; the glyph's
    /// colour must be the full-strength text colour, not the row's inherited
    /// (already faded) one, or monochrome glyphs fade twice.
    #[gpui::test]
    fn a_pending_rows_status_glyph_is_dimmed_once(cx: &mut TestAppContext) {
        cx.update(|cx| {
            themes::init_default(cx);
            let registry = themes::ThemeRegistry::global(cx);
            for name in [themes::DEFAULT_LIGHT, themes::DEFAULT_DARK] {
                let theme = registry.get(name).unwrap();
                let colors = theme.colors();
                let mut glyph = status_glyph("ok".into(), 0.5, colors);
                assert_eq!(glyph.style().opacity, Some(0.5), "{name}: one multiply");
                assert_eq!(
                    glyph.style().text.color,
                    Some(colors.text),
                    "{name}: full-strength glyph colour"
                );
                assert_ne!(
                    glyph.style().text.color,
                    Some(colors.text.opacity(0.5)),
                    "{name}: not the row's faded colour"
                );
            }
        });
    }
}
