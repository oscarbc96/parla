//! The strip above the timeline: the open conversation's name, topic and
//! member count.

use domain::{Conversation, ConversationKind, WorkspaceState};
use gpui::prelude::FluentBuilder as _;
use gpui::{
    AnyElement, App, AppContext as _, InteractiveElement as _, IntoElement, ParentElement as _,
    StatefulInteractiveElement as _, Styled as _, div, px,
};
use themes::{Theme, parla_tokens};

use crate::rich_text::{OpenConversation, OpenUser, RichColors, RichTextCx, render_rich_text};
use crate::sidebar::{MemberIndex, conversation_label, group_member_names, presence_dot};
use crate::timeline::TimelineSource;

/// Height of the header strip (the row with the name and the buttons).
pub const HEIGHT: gpui::Pixels = themes::metrics::LAYOUT_HEADER;

/// Height of the whole header: the strip plus the tab row. Anchors under the
/// header (the pins popover) start here.
pub const TOTAL_HEIGHT: gpui::Pixels = themes::metrics::LAYOUT_HEADER_TOTAL;

/// Whether `c` gets the Messages/Files tab row. A direct or group message has
/// none (board DirectMessages): its header is the 60 px strip alone.
pub fn has_tabs(c: &Conversation) -> bool {
    !matches!(c.kind, ConversationKind::Direct | ConversationKind::Group)
}

/// The header strip of `c`: the name, over the topic or a direct message's
/// status line when it has one, and the rule under them.
fn strip_height(c: &Conversation) -> gpui::Pixels {
    use themes::metrics as m;
    let least = if has_tabs(c) {
        HEIGHT
    } else {
        m::LAYOUT_HEADER_DM
    };
    let direct = c.kind == ConversationKind::Direct && c.peer.is_some();
    let second = if direct || !c.topic.is_empty() {
        m::text_rows(px(0.0), &[m::font_size_xs()])
    } else {
        px(0.0)
    };
    // The name's line, or the star button beside it when that is taller.
    let name = m::text_rows(m::LAYOUT_TITLEBAR_BUTTON, &[m::font_size_xl()]);
    let rows = name + second;
    if rows > least {
        rows + m::border_width_hairline()
    } else {
        least
    }
}

/// Height of `c`'s whole header, tab row included when it has one.
pub fn total_height(c: &Conversation) -> gpui::Pixels {
    if has_tabs(c) {
        strip_height(c) + themes::metrics::LAYOUT_TAB_HEIGHT
    } else {
        strip_height(c)
    }
}

/// The header text parts for a conversation.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HeaderInfo {
    /// Name with its `# ` or lock prefix.
    pub title: String,
    /// Empty when the conversation has no topic.
    pub topic: String,
    pub member_count: Option<u32>,
    /// A direct message's peer is active (`Some(true)`) or away; `None` when
    /// unknown or not a direct message.
    pub presence: Option<bool>,
}

/// The peer's presence for a direct message (`None` for other kinds or unknown).
pub fn dm_presence(state: &WorkspaceState, c: &Conversation) -> Option<bool> {
    domain::sidebar::peer_presence(state, c).map(|p| p == domain::sidebar::Presence::Active)
}

/// The line under a direct message's name: the peer's presence, their local
/// time (when their profile has a zone) and their status, joined by a middle
/// dot. `None` for other kinds, or when nothing is known.
pub fn dm_subtitle(
    state: &WorkspaceState,
    c: &Conversation,
    now: jiff::Timestamp,
    clock: settings::Clock,
    l: &i18n::Localizer,
) -> Option<String> {
    let (ConversationKind::Direct, Some(peer)) = (&c.kind, &c.peer) else {
        return None;
    };
    let profile = state.profiles.get(peer);
    let mut parts = Vec::new();
    if let Some(active) = state.presence.get(peer) {
        parts.push(if *active {
            t!(l, "profile-presence-active").into_owned()
        } else {
            t!(l, "profile-presence-away").into_owned()
        });
    }
    if let Some((name, tz)) = profile
        .and_then(|p| p.tz.as_deref())
        .and_then(|z| Some((z, jiff::tz::TimeZone::get(z).ok()?)))
    {
        let time = l.time(now, &tz, crate::message_row::hour_cycle(clock));
        // The zone's city: "Asia/Tokyo" is Tokyo, "America/New_York" New York.
        let city = name
            .rsplit_once('/')
            .map(|(_, c)| c.replace('_', " "))
            .filter(|c| !c.is_empty());
        parts.push(
            match city {
                Some(city) => t!(l, "header-dm-local-time-city", time = time, city = city),
                None => t!(l, "header-dm-local-time", time = time),
            }
            .into_owned(),
        );
    }
    let status = state
        .members
        .get(peer)
        .and_then(|m| m.status.as_ref())
        .or_else(|| profile.and_then(|p| p.status.as_ref()))
        .filter(|s| domain::status_visible(s, now.as_second()))
        .filter(|s| s.emoji.is_some() || !s.text.trim().is_empty());
    if let Some(s) = status {
        parts.push(match (&s.emoji, s.text.trim()) {
            (Some(e), "") => crate::reactions::glyph(e),
            (Some(e), t) => format!("{} {t}", crate::reactions::glyph(e)),
            (None, t) => t.to_string(),
        });
    }
    (!parts.is_empty()).then(|| parts.join(" \u{b7} "))
}

/// What the header shows for `c`.
pub fn header_info(state: &WorkspaceState, c: &Conversation, l: &i18n::Localizer) -> HeaderInfo {
    // The handle index (a walk over every member) is only read when the group's
    // member ids do not resolve; build it just then.
    let name = match c.kind {
        ConversationKind::Group if group_member_names(state, c).is_none() => {
            conversation_label(state, &MemberIndex::build(state), c, l)
        }
        _ => conversation_label(state, &MemberIndex::default(), c, l),
    };
    let prefix = match c.kind {
        ConversationKind::Channel => "# ",
        ConversationKind::PrivateChannel => "\u{1F512} ",
        ConversationKind::Direct | ConversationKind::Group => "",
    };
    HeaderInfo {
        title: format!("{prefix}{name}"),
        topic: c.topic.trim().to_string(),
        presence: dm_presence(state, c),
        member_count: match c.kind {
            ConversationKind::Direct => None,
            // Exact when the provider lists the members (the signed-in user is
            // one of them); otherwise the names in the group's title plus self.
            ConversationKind::Group if c.member_count.is_none() && !c.member_ids.is_empty() => {
                Some(c.member_ids.len() as u32)
            }
            ConversationKind::Group if c.member_count.is_none() => {
                // The participants may or may not list the signed-in user.
                let me = state
                    .self_user
                    .as_ref()
                    .and_then(|u| state.members.get(u))
                    .map(|m| &m.handle)
                    .filter(|h| !h.is_empty());
                let others = c.participants.iter().filter(|p| Some(*p) != me).count();
                (!c.participants.is_empty()).then_some(others as u32 + 1)
            }
            _ => c.member_count,
        },
    }
}

/// The topic on one line: parsed with the provider's markup, so links, mentions,
/// channels and emoji render like in messages; it ends in an ellipsis.
fn topic_element(
    source: &dyn TimelineSource,
    topic: &str,
    theme: &Theme,
    actions: &HeaderActions,
    cx: &App,
) -> AnyElement {
    let rich = source.content().parse_text(topic);
    let mut rcx = RichTextCx::new(
        source,
        RichColors::from_theme(theme),
        i18n::gpui::localizer(cx),
        crate::time_zone(cx),
    );
    rcx.on_open_conversation = actions.conversation.clone();
    rcx.on_open_user = actions.user.clone();
    rcx.on_open_group = actions.group.clone();
    if media::has_image_cache(cx) {
        rcx.emoji = Some(&media::emoji_hook);
    }
    div()
        .debug_selector(|| "conversation-topic".into())
        .flex_1()
        .min_w_0()
        .max_h(themes::metrics::text_rows(
            themes::metrics::SPACE_7,
            &[themes::metrics::font_size_xs()],
        ))
        .overflow_hidden()
        .whitespace_nowrap()
        .text_ellipsis()
        .text_size(themes::metrics::font_size_xs())
        .text_color(parla_tokens(theme).text_subtle)
        .child(render_rich_text(&rich, &rcx))
        .into_any_element()
}

/// What a click on a channel link or a mention in the topic does, and what the
/// header's buttons do. A button without an action is not drawn.
#[derive(Clone, Default)]
pub struct HeaderActions {
    pub conversation: Option<OpenConversation>,
    pub user: Option<OpenUser>,
    /// A group mention in the topic was clicked.
    pub group: Option<crate::rich_text::OpenGroup>,
    /// The bell: opens the notification controls (level and mute) of the
    /// conversation under the button.
    pub notify_menu: Option<NotifyMenuFn>,
    /// The More button: opens the conversation's action menu (details, pop out)
    /// under the button. It does not repeat the notification controls.
    pub more_menu: Option<NotifyMenuFn>,
    /// The title menu: the conversation's name and a chevron open its
    /// actions (details, notifications, star, link, pop out, mute, leave)
    /// under the name. Without it the name is plain text.
    pub title_menu: Option<NotifyMenuFn>,
    /// The title menu is open: the name button reads as expanded.
    pub title_menu_open: bool,
    /// The pins button (present only when the provider has pins): toggles the
    /// conversation's pins popover.
    pub pins: Option<PinsFn>,
    /// The star button: toggles the conversation's star. Present only when the
    /// provider keeps stars; `starred` is its state.
    pub star: Option<ToggleFn>,
    pub starred: bool,
    /// The details button: toggles the details panel; `details_open` marks it
    /// as pressed.
    pub details: Option<ToggleFn>,
    pub details_open: bool,
    /// The member count and the avatar stack: open the details panel on its
    /// Members tab (and keep it open when it already is).
    pub members: Option<ToggleFn>,
    /// The Live call button. The host passes it only where the live call bar would
    /// offer Start or Join (nothing while the user is in that live call or its
    /// call is open); it runs the bar's own action.
    pub live_call: Option<ToggleFn>,
    /// A second call action beside the live call one (a webinar to start): the
    /// host passes it only where it applies and says its label. The desktop
    /// app passes none, so its header is as before.
    pub webinar: Option<HeaderAction>,
    /// The running call's pill, at the row's right end where the pill sits in
    /// the header (see [`crate::CALL_PILL_PLACE`]).
    pub call: Option<gpui::Entity<crate::CallPill>>,
    /// The pill shows two marks (see [`crate::CallPill::two_marks`]), so it
    /// needs more of a narrow row.
    pub call_two_marks: bool,
    /// The row's width, from a host that knows it: with the pill in a narrow
    /// row the rest makes room, so its Mute and Leave never clip.
    pub width: Option<gpui::Pixels>,
    /// The user is in a call, wherever its pill sits: in a tight row the
    /// header's buttons make room for the channel name.
    pub in_call: bool,
    /// The clock a direct message peer's local time is shown with; `None`
    /// is the 24-hour clock.
    pub clock: Option<settings::Clock>,
    /// The tab shown under the header.
    pub tab: ConversationTab,
    /// Switches the tab. Without it only the Messages tab is drawn.
    pub switch_tab: Option<TabFn>,
    /// The open conversation has a canvas: the Canvas tab is drawn after
    /// Files (needs `switch_tab`).
    pub canvas: bool,
    /// The conversation's bookmarks, drawn as plain links after the tabs (the
    /// Main board keeps them in the tab row, past a divider). Built lazily so
    /// the header owns no bookmarks state.
    pub bookmarks: Option<std::rc::Rc<dyn Fn() -> AnyElement>>,
    /// The workspace of the conversation, named after it while the window
    /// holds panes of two or more.
    pub workspace: Option<gpui::SharedString>,
    /// Set when the header is a window's titlebar (a pop-out).
    pub titlebar: Option<HeaderTitlebar>,
    /// Set when the header's ground can be dragged: the number of its pane in
    /// a split window.
    pub pane_drag: Option<u32>,
}

/// The ring around the pane a dragged header would swap with, over all of it.
pub fn pane_drop_ring(color: gpui::Hsla) -> gpui::Div {
    div()
        .absolute()
        .inset_0()
        .border(themes::metrics::LAYOUT_SELECTION_RING)
        .border_color(color)
}

/// A pane header being dragged: the number of its pane.
pub struct PaneHeaderDrag(pub u32);

/// A press on a titlebar header's ground (starts the window drag).
pub type TitlebarDrag = std::rc::Rc<dyn Fn(&gpui::MouseDownEvent, &mut gpui::Window, &mut App)>;

/// The header is a window's titlebar (a pop-out): `inset` clears the traffic
/// lights, a press on the header's ground runs `drag`, and its controls keep
/// their presses (a press on one never drags the window).
#[derive(Clone)]
pub struct HeaderTitlebar {
    pub inset: gpui::Pixels,
    pub drag: TitlebarDrag,
}

/// Keeps a press on a header control from reaching the row's drag handler.
/// A no-op when the row drags nothing.
///
/// The stop is on a wrapper: an element's focus transfer runs after its own
/// mouse-down listeners, so on the control itself it would keep the control,
/// and with it its pane, from taking the focus.
fn guard(el: impl IntoElement, on: bool) -> AnyElement {
    if on {
        stop_press(div().flex().flex_none().child(el)).into_any_element()
    } else {
        el.into_any_element()
    }
}

fn stop_press(el: gpui::Div) -> gpui::Div {
    el.on_mouse_down(gpui::MouseButton::Left, |_, _, cx| cx.stop_propagation())
}

/// A header action a host adds, with its words (already in the user's
/// language).
#[derive(Clone)]
pub struct HeaderAction {
    pub label: gpui::SharedString,
    pub run: ToggleFn,
}

/// The views of a conversation under its header.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ConversationTab {
    #[default]
    Messages,
    /// The files shared in the conversation.
    Files,
    /// The conversation's canvas, read-only (only where it has one).
    Canvas,
}

/// Shows a tab of the open conversation.
pub type TabFn = std::rc::Rc<dyn Fn(ConversationTab, &mut gpui::Window, &mut App)>;

/// Runs an action for a conversation (toggle pins, star or details, show its
/// members, start or join its live call).
pub type ToggleFn = std::rc::Rc<dyn Fn(&domain::ConversationId, &mut gpui::Window, &mut App)>;

/// Toggles the pins popover of a conversation.
pub type PinsFn = ToggleFn;

/// Opens a menu of a conversation at a point: the bottom left of the button
/// that was activated.
pub type NotifyMenuFn = std::rc::Rc<
    dyn Fn(&domain::ConversationId, gpui::Point<gpui::Pixels>, &mut gpui::Window, &mut App),
>;

/// What a header icon button runs when activated.
type ButtonFn = Box<dyn Fn(&mut gpui::Window, &mut App)>;

/// The bounds a header button was last painted at, for anchoring its menu.
type Anchor = std::rc::Rc<std::cell::Cell<gpui::Bounds<gpui::Pixels>>>;

/// Records the painted bounds of `el` in `anchor`.
fn track_bounds(el: gpui::Stateful<gpui::Div>, anchor: Anchor) -> gpui::Stateful<gpui::Div> {
    el.relative().child(
        gpui::canvas(|_, _, _| (), move |bounds, _, _, _| anchor.set(bounds))
            .absolute()
            // From the border box, not inside the element's padding.
            .top_0()
            .left_0()
            .size_full(),
    )
}

/// The point a menu opens at: under the button's left edge.
pub fn menu_anchor(b: gpui::Bounds<gpui::Pixels>) -> gpui::Point<gpui::Pixels> {
    gpui::point(b.left(), b.bottom() + themes::metrics::SPACE_2)
}

/// People whose avatars the header stacks, at most.
const STACK_MAX: usize = 3;

/// A text-and-icon button on the header strip (Live call, the member count): a tab
/// stop with the focus ring that Enter and Space activate.
fn text_button(
    id: &'static str,
    label: String,
    aria: gpui::SharedString,
    lead: AnyElement,
    colors: &themes::ThemeColors,
    on_activate: impl Fn(&mut gpui::Window, &mut App) + 'static,
) -> gpui::Stateful<gpui::Div> {
    text_button_hover(
        id,
        label,
        aria,
        lead,
        colors,
        colors.element_hover,
        on_activate,
    )
}

/// [`text_button`] with its own hover ground (a filled button keeps its
/// colour family on hover). GPUI allows one hover style per element.
fn text_button_hover(
    id: &'static str,
    label: String,
    aria: gpui::SharedString,
    lead: AnyElement,
    colors: &themes::ThemeColors,
    hover: gpui::Hsla,
    on_activate: impl Fn(&mut gpui::Window, &mut App) + 'static,
) -> gpui::Stateful<gpui::Div> {
    crate::controls::on_activate_app(
        div()
            .id(id)
            .debug_selector(move || id.to_string())
            .role(gpui::Role::Button)
            .aria_label(aria)
            .flex()
            .flex_none()
            .items_center()
            .gap(themes::metrics::SPACE_3)
            .h(themes::metrics::text_rows(
                themes::metrics::LAYOUT_TITLEBAR_BUTTON,
                &[themes::metrics::font_size_sm()],
            ))
            .px(themes::metrics::SPACE_4)
            .rounded(themes::metrics::radius_md())
            .text_size(themes::metrics::font_size_sm())
            .font_weight(themes::metrics::font_weight_semibold())
            .text_color(colors.text)
            .cursor_pointer()
            .tab_stop(true)
            .focusable()
            .focus_visible(crate::controls::focus_style(colors))
            .hover(move |d| d.bg(hover))
            .child(lead)
            .child(label),
        on_activate,
    )
}

/// The green of a Join, at rest and under the pointer. A colour change, not
/// element opacity: GPUI Fast multiplies opacity into each paint.
fn live_call_join_fill(theme: &Theme) -> (gpui::Hsla, gpui::Hsla) {
    let success = theme.status().success;
    let hover = themes::color::faded(
        parla_tokens(theme).success_hover,
        theme.colors().surface_background,
        1.0,
    );
    (success, hover)
}

/// The success-filled "Join" of a channel with a live call.
fn live_call_join(
    theme: &themes::Theme,
    label: String,
    on_activate: impl Fn(&mut gpui::Window, &mut App) + 'static,
) -> gpui::Stateful<gpui::Div> {
    use crate::icon::{Icon, IconName};
    let colors = theme.colors();
    let (success, hover) = live_call_join_fill(theme);
    let on = parla_tokens(theme).on_success;
    text_button_hover(
        "header-live-call",
        label.clone(),
        label.into(),
        Icon::new(IconName::Phone)
            .size(themes::metrics::ICON_SIZE_SM)
            .color(on)
            .into_any_element(),
        colors,
        hover,
        on_activate,
    )
    .bg(success)
    .text_color(on)
    .text_size(themes::metrics::font_size_xs())
}

/// The header's outlined action button (the webinar entry): 30 px, a 1 px frame on the
/// surface ground, muted label and medium weight, as on the Main board.
fn outlined_button(
    id: &'static str,
    label: String,
    lead: AnyElement,
    colors: &themes::ThemeColors,
    on_activate: impl Fn(&mut gpui::Window, &mut App) + 'static,
) -> gpui::Stateful<gpui::Div> {
    let hover = colors.element_hover;
    let (text, muted) = (colors.text, colors.text_muted);
    crate::controls::on_activate_app(
        div()
            .id(id)
            .debug_selector(move || id.to_string())
            .role(gpui::Role::Button)
            .aria_label(label.clone())
            .flex()
            .flex_none()
            .items_center()
            .gap(themes::metrics::SPACE_3)
            .h(themes::metrics::ruled_rows(
                themes::metrics::LAYOUT_HEADER_ACTION,
                &[themes::metrics::font_size_sm()],
                themes::metrics::border_width_hairline() * 2.0,
            ))
            .px(themes::metrics::SPACE_4)
            .rounded(themes::metrics::radius_chrome())
            .border(themes::metrics::border_width_hairline())
            .border_color(colors.border)
            .bg(colors.surface_background)
            .text_size(themes::metrics::font_size_sm())
            .font_weight(themes::metrics::font_weight_medium())
            .text_color(muted)
            .cursor_pointer()
            .tab_stop(true)
            .focusable()
            .focus_visible(crate::controls::focus_style(colors))
            .hover(move |d| d.bg(hover).text_color(text))
            .child(lead)
            .child(label),
        on_activate,
    )
}

/// The conversation's kind icon and name. With a title menu they are its
/// button, with a chevron after the name (board Main): a tab stop with the
/// focus ring that a click, Enter or Space opens the menu under.
fn title_name(
    c: &Conversation,
    kind_icon: Option<crate::icon::IconName>,
    name: &str,
    colors: &themes::ThemeColors,
    tokens: &themes::ParlaTokens,
    actions: &HeaderActions,
    l: &i18n::Localizer,
) -> AnyElement {
    use crate::icon::{Icon, IconName};
    let parts = div()
        .flex()
        .items_center()
        .gap(themes::metrics::SPACE_3)
        .min_w_0()
        .when_some(kind_icon, |d, icon| {
            d.child(
                Icon::new(icon)
                    .size(themes::metrics::ICON_SIZE_LG)
                    .color(colors.text_muted),
            )
        })
        .child(
            div()
                .debug_selector(|| "header-name".into())
                .min_w_0()
                .overflow_hidden()
                .whitespace_nowrap()
                .text_ellipsis()
                .text_size(themes::metrics::font_size_xl())
                .font_weight(themes::metrics::font_weight_bold())
                .child(name.to_string()),
        )
        // A channel shared with other organisations: the globe after the name.
        .when(c.external && kind_icon.is_some(), |d| {
            d.child(crate::external::shared_mark(
                "header-external",
                || "header-external".to_string(),
                crate::external::shared_label(l),
                themes::metrics::ICON_SIZE_MD,
                colors.text_muted,
            ))
        });
    let Some(open) = actions.title_menu.clone() else {
        return parts.into_any_element();
    };
    let id = c.id.clone();
    let anchor: Anchor = Anchor::default();
    let at = anchor.clone();
    let hover = colors.element_hover;
    let button = crate::controls::on_activate_app(
        div()
            .id("header-title-menu")
            .debug_selector(|| "header-title-menu".into())
            .role(gpui::Role::Button)
            .aria_label({
                let name = match &actions.workspace {
                    Some(ws) => t!(
                        l,
                        "header-name-workspace",
                        name = name.to_string(),
                        workspace = ws.to_string()
                    )
                    .into_owned(),
                    None => name.to_string(),
                };
                t!(l, "header-title-menu", name = name).into_owned()
            })
            .aria_expanded(actions.title_menu_open)
            .flex()
            .items_center()
            .gap(themes::metrics::SPACE_2)
            .min_w_0()
            // The ground reaches past the name; the name stays where it was.
            .ml(-themes::metrics::SPACE_2)
            .px(themes::metrics::SPACE_2)
            .rounded(themes::metrics::radius_sm())
            .cursor_pointer()
            .tab_stop(true)
            .focusable()
            .focus_visible(crate::controls::focus_style(colors))
            .hover(move |d| d.bg(hover))
            .when(actions.title_menu_open, |d| d.bg(hover))
            .child(parts)
            .child(
                div()
                    .debug_selector(|| "header-title-chevron".into())
                    .flex_none()
                    .child(
                        Icon::new(IconName::ChevDown)
                            .size(themes::metrics::ICON_SIZE_SM)
                            .color(tokens.text_subtle),
                    ),
            ),
        move |window, cx| open(&id, menu_anchor(at.get()), window, cx),
    );
    // A press on the name opens its menu and never drags the pane.
    let button = track_bounds(button, anchor);
    if actions.pane_drag.is_some() {
        stop_press(div().flex().min_w_0().child(button)).into_any_element()
    } else {
        button.into_any_element()
    }
}

/// What the header of `c` gives up beside the call pill.
struct PillRow {
    pill_row: Option<gpui::Pixels>,
    narrow: bool,
    tight: bool,
    /// The people, the star and a live call's button go: the row is tight, or
    /// it is narrow and also has another call to join or the Read only chip.
    crowded: bool,
    bare: bool,
}

impl PillRow {
    fn of(state: &WorkspaceState, c: &Conversation, actions: &HeaderActions) -> Self {
        let other_call = actions.live_call.is_some() && state.live_calls.contains_key(&c.id);
        // With the pill in the title bar the Read only chip stays, and takes
        // the room a narrow row of a call needs for the name.
        let chip = state.session == domain::Session::Expired && actions.call.is_none();
        // With the pill in the title bar, a tight row of a call drops the same
        // buttons, and so does a narrow one with Join or the chip in it, so the
        // name stays.
        let pill_row = actions.width.filter(|&w| {
            actions.call.is_some()
                || (actions.in_call
                    && (crate::call_pill::header_is_tight(w)
                        || (crate::call_pill::header_is_narrow(w) && (other_call || chip))))
        });
        let narrow = pill_row.is_some_and(crate::call_pill::header_is_narrow);
        let tight = pill_row.is_some_and(crate::call_pill::header_is_tight);
        Self {
            pill_row,
            narrow,
            tight,
            crowded: tight || (narrow && (other_call || chip)),
            bare: actions.title_menu.is_some()
                && pill_row.is_some_and(crate::call_pill::header_is_bare),
        }
    }
}

/// The buttons a narrow header leaves out, for More to offer.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct HeaderDropped {
    pub star: bool,
    pub members: bool,
    pub live_call: bool,
    pub profile: bool,
}

/// What [`conversation_header`] leaves out of `c`'s row with these `actions`.
pub fn header_dropped(
    state: &WorkspaceState,
    c: &Conversation,
    actions: &HeaderActions,
) -> HeaderDropped {
    let row = PillRow::of(state, c, actions);
    HeaderDropped {
        star: row.crowded && actions.star.is_some(),
        members: row.crowded && actions.members.is_some() && c.member_count.is_some(),
        live_call: row.crowded && actions.live_call.is_some(),
        profile: row.tight && actions.user.is_some() && c.peer.is_some(),
    }
}

/// The header element for `c`.
pub fn conversation_header(
    source: &dyn TimelineSource,
    state: &WorkspaceState,
    c: &Conversation,
    theme: &Theme,
    actions: &HeaderActions,
    cx: &App,
) -> AnyElement {
    use crate::controls::{IconButtonSize, icon_button_styled, icon_button_styled_hover};
    use crate::icon::{Icon, IconName};
    let l = i18n::gpui::localizer(cx);
    let info = header_info(state, c, &l);
    let colors = theme.colors();
    let tokens = parla_tokens(theme);
    let (kind_icon, name) = match c.kind {
        ConversationKind::Channel => (
            Some(IconName::Hash),
            info.title.strip_prefix("# ").unwrap_or(&info.title),
        ),
        ConversationKind::PrivateChannel => (
            Some(IconName::Lock),
            info.title.strip_prefix("\u{1F512} ").unwrap_or(&info.title),
        ),
        ConversationKind::Direct | ConversationKind::Group => (None, info.title.as_str()),
    };
    let button = |id: &'static str,
                  icon: IconName,
                  label: String,
                  on: bool,
                  color: Option<gpui::Hsla>,
                  f: ButtonFn| {
        icon_button_styled(id, icon, label, IconButtonSize::Large, color, on, colors, f)
            .debug_selector(move || id.to_string())
    };
    // A direct message shows its peer: an avatar with the presence dot, and a
    // line with presence, local time and status under the name.
    let peer = match c.kind {
        ConversationKind::Direct => c.peer.clone(),
        _ => None,
    };
    let subtitle = peer.as_ref().and_then(|_| {
        dm_subtitle(
            state,
            c,
            crate::now(cx),
            actions.clock.unwrap_or(settings::Clock::H24),
            &l,
        )
    });
    let dm_org = peer
        .as_ref()
        .and_then(|p| crate::external::org_label(state.members.get(p), &l));
    let guarded = actions.titlebar.is_some() || actions.pane_drag.is_some();
    // The room the pill leaves. Narrow: the badge, which says the call again,
    // goes, and with another call to join so do the people, the star and its
    // button. Tight: those go anyway, and a direct message's avatar and
    // profile button. More offers what went. Beside a side panel, under the
    // centre pane's minimum, only the name, More and the pill stay: the two
    // menus open the rest.
    let PillRow {
        pill_row,
        narrow,
        tight,
        crowded,
        bare,
    } = PillRow::of(state, c, actions);
    let mut title = div()
        .flex()
        .items_center()
        .gap(themes::metrics::SPACE_3)
        .min_w_0()
        .when_some(info.presence.filter(|_| peer.is_none()), |d, active| {
            d.child(presence_dot(
                "header-presence",
                active,
                tokens.presence_active,
                tokens.presence_away,
            ))
        })
        .child(title_name(c, kind_icon, name, colors, &tokens, actions, &l))
        // A direct message with someone from another organisation: theirs,
        // muted, after the name.
        .when_some(dm_org, |d, org| {
            d.child(
                div()
                    .debug_selector(|| "header-dm-org".into())
                    .min_w_0()
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .text_ellipsis()
                    .text_size(themes::metrics::font_size_sm())
                    .text_color(colors.text_muted)
                    .child(org),
            )
        })
        .when_some(actions.workspace.clone(), |d, workspace| {
            d.child(crate::pane_workspace::mark(workspace, cx))
        });
    if let Some(toggle) = actions.star.clone().filter(|_| !crowded) {
        let id = c.id.clone();
        let label = if actions.starred {
            t!(&l, "header-unstar")
        } else {
            t!(&l, "header-star")
        }
        .into_owned();
        title = title.child(guard(
            button(
                "header-star",
                IconName::Star,
                label,
                false,
                actions.starred.then_some(tokens.logo.accent_1),
                Box::new(move |window, cx| toggle(&id, window, cx)),
            ),
            guarded,
        ));
    }
    // Beside the pill the column asks for the width of its name, not of the
    // lines under it: the pill gives way before the name is cut, and the topic
    // and a status still cut at the column's edge.
    let under = || {
        div()
            .flex()
            .when(pill_row.is_some(), |d| d.w_0().min_w_full())
    };
    let mut left = div()
        .flex()
        .flex_col()
        .flex_1()
        .min_w_0()
        .when(pill_row.is_some(), |d| d.flex_auto())
        // Its icon and chevron, and the star while it shows: the pill's label
        // gives way before them.
        .when(pill_row.is_some(), |d| {
            d.min_w(if tight {
                themes::metrics::SPACE_10
            } else {
                themes::metrics::SPACE_10 * 2.0
            })
        })
        .child(title)
        .when_some(subtitle, |d, line| {
            d.child(
                under().child(
                    div()
                        .debug_selector(|| "header-dm-subtitle".into())
                        .flex_1()
                        .min_w_0()
                        .overflow_hidden()
                        .whitespace_nowrap()
                        .text_ellipsis()
                        .text_size(themes::metrics::font_size_xs())
                        .text_color(tokens.text_subtle)
                        .child(line),
                ),
            )
        })
        .when(!info.topic.is_empty(), |d| {
            // A row of its own: the one-line ellipsis layout is cheap there and
            // allocates ten times more as a bare child of the column.
            let mut topic = topic_element(source, &info.topic, theme, actions, cx);
            // Something of the topic's own to take the focus, so its pane does.
            if actions.pane_drag.is_some() {
                topic = div()
                    .id("header-topic")
                    .focusable()
                    .flex()
                    .flex_1()
                    .min_w_0()
                    .child(topic)
                    .into_any_element();
            }
            let row = under().child(topic);
            d.child(if guarded { stop_press(row) } else { row })
        });
    left = left.debug_selector(|| "conversation-title".into());
    let edge = if tight || bare {
        themes::metrics::SPACE_4
    } else {
        themes::metrics::SPACE_7
    };
    let mut row = div()
        .id("conversation-header")
        .debug_selector(|| "conversation-header".into())
        .flex()
        .flex_none()
        .items_center()
        .gap(if tight || bare {
            themes::metrics::SPACE_3
        } else {
            themes::metrics::SPACE_5
        })
        .w_full()
        .h(strip_height(c))
        .pr(edge)
        .pl(actions.titlebar.as_ref().map_or(edge, |t| t.inset))
        .bg(colors.surface_background)
        .border_b(themes::metrics::border_width_hairline())
        .border_color(tokens.border_subtle)
        .when_some(actions.titlebar.clone(), |d, t| {
            d.on_mouse_down(gpui::MouseButton::Left, move |e, window, cx| {
                (t.drag)(e, window, cx)
            })
        })
        .when_some(actions.pane_drag, |d, pane| {
            d.on_drag(PaneHeaderDrag(pane), |_, _, _, cx| {
                cx.new(|_| crate::sidebar_handle::NoGhost)
            })
        })
        .when(peer.is_some() && !tight, |d| {
            d.child(
                div().debug_selector(|| "header-dm-avatar".into()).child(
                    crate::message_row::avatar_with_presence(
                        name,
                        crate::badge::initials(name).into(),
                        theme,
                        themes::metrics::LAYOUT_AVATAR_MD,
                        info.presence,
                        ("header-presence", colors.surface_background),
                        peer.as_ref()
                            .and_then(|u| state.members.get(u))
                            .and_then(|m| m.avatar_for(themes::metrics::LAYOUT_AVATAR_MD.as_f32())),
                    ),
                ),
            )
        })
        .child(left);
    // Signed out: what shows is the local copy and nothing can be sent (board
    // States, "Session expired"). The workspace's rail tile and the composer say
    // it too, so a row with the pill leaves it out.
    if state.session == domain::Session::Expired && actions.call.is_none() {
        row = row.child(
            div()
                .debug_selector(|| "header-read-only".into())
                .flex()
                .flex_none()
                .items_center()
                .gap(themes::metrics::SPACE_3)
                .h(themes::metrics::ruled_rows(
                    themes::metrics::LAYOUT_STATUS_PILL,
                    &[themes::metrics::font_size_2xs()],
                    themes::metrics::border_width_hairline() * 2.0,
                ))
                .px(themes::metrics::SPACE_4)
                .rounded(themes::metrics::radius_full())
                .bg(tokens.bg_sunken)
                .border(themes::metrics::border_width_hairline())
                .border_color(colors.border)
                .text_size(themes::metrics::font_size_2xs())
                .font_weight(themes::metrics::font_weight_medium())
                .text_color(colors.text_muted)
                .child(
                    Icon::new(IconName::Eye)
                        .size(themes::metrics::ICON_SIZE_SM)
                        .color(colors.text_muted),
                )
                .child(t!(&l, "header-read-only").into_owned()),
        );
    }
    if let Some(n) = info.member_count.filter(|_| !crowded) {
        let (people, recent) = people_for_stack(state, c);
        let count = t!(&l, "header-members", count = n).into_owned();
        let tip = if recent {
            t!(&l, "header-members-recent", members = count.clone()).into_owned()
        } else {
            count.clone()
        };
        let mut stack = div().flex().items_center();
        for (i, (name, picture)) in people.iter().enumerate() {
            stack = stack.child(
                div()
                    .when(i > 0, |d| d.ml(-themes::metrics::SPACE_3))
                    .rounded(themes::metrics::radius_avatar())
                    .border(themes::metrics::border_width_strong())
                    .border_color(colors.surface_background)
                    .child(crate::message_row::avatar_sized(
                        name,
                        theme,
                        themes::metrics::LAYOUT_AVATAR_THREAD,
                        picture.as_ref(),
                    )),
            );
        }
        let lead = stack.into_any_element();
        let n_text = n.to_string();
        row = match actions.members.clone() {
            Some(open) => {
                let id = c.id.clone();
                row.child(guard(
                    text_button(
                        "header-members",
                        n_text,
                        count.clone().into(),
                        lead,
                        colors,
                        move |window, cx| open(&id, window, cx),
                    )
                    .text_size(themes::metrics::font_size_xs())
                    .tooltip(crate::reactions::tooltip_view(tip)),
                    guarded,
                ))
            }
            None => row.child(
                div()
                    .id("header-members")
                    .debug_selector(|| "header-members".into())
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap(themes::metrics::SPACE_3)
                    .text_size(themes::metrics::font_size_xs())
                    .font_weight(themes::metrics::font_weight_semibold())
                    .text_color(colors.text_muted)
                    .tooltip(crate::reactions::tooltip_view(tip))
                    .child(lead)
                    .child(n_text),
            ),
        };
    }
    // A live call here: the live call pill, and Join is the success
    // filled "Join" button (the board's CallInChannel header).
    let has_live_call = state.live_calls.contains_key(&c.id);
    if has_live_call && !narrow {
        row = row.child(
            crate::call_card::live_pill(
                t!(&l, "live-call-live-pill").to_uppercase(),
                theme.status().success,
                tokens.success_soft,
            )
            .debug_selector(|| "header-live-call-live".into()),
        );
    }
    if let Some(join) = actions.live_call.clone().filter(|_| !crowded) {
        let id = c.id.clone();
        let label = t!(&l, "header-live-call").into_owned();
        // A live call draws the success-filled "Join" (board
        // CallInChannel); otherwise Call is an icon button like its
        // neighbours.
        row = row.child(guard(
            if has_live_call {
                let join_label = t!(&l, "header-join-live-call").into_owned();
                if pill_row.is_some() {
                    let (success, hover) = live_call_join_fill(theme);
                    // Beside the pill of the call this user is in, the button
                    // of another one is its icon: the label has no room. Alone,
                    // it takes whichever colour reads on the green.
                    let on = themes::readable_on(
                        success,
                        parla_tokens(theme).on_success,
                        colors.surface_background,
                    );
                    icon_button_styled_hover(
                        "header-live-call",
                        IconName::Phone,
                        join_label,
                        IconButtonSize::Large,
                        Some(on),
                        false,
                        hover,
                        colors,
                        move |window, cx| join(&id, window, cx),
                    )
                    .debug_selector(|| "header-live-call".into())
                    .bg(success)
                } else {
                    live_call_join(theme, join_label, move |window, cx| join(&id, window, cx))
                }
            } else {
                button(
                    "header-live-call",
                    IconName::Phone,
                    label,
                    false,
                    None,
                    Box::new(move |window, cx| join(&id, window, cx)),
                )
            },
            guarded,
        ));
    }
    if let Some(w) = actions.webinar.clone() {
        let (id, run) = (c.id.clone(), w.run);
        row = row.child(guard(
            outlined_button(
                "header-webinar",
                w.label.to_string(),
                Icon::new(IconName::Video)
                    .size(themes::metrics::ICON_SIZE_MD)
                    .color(colors.text_muted)
                    .into_any_element(),
                colors,
                move |window, cx| run(&id, window, cx),
            ),
            guarded,
        ));
    }
    if let (Some(user), Some(open)) = (peer.clone(), actions.user.clone().filter(|_| !tight)) {
        row = row.child(guard(
            button(
                "header-profile",
                IconName::User,
                t!(&l, "header-profile").into_owned(),
                false,
                None,
                Box::new(move |window, cx| open(user.clone(), window, cx)),
            ),
            guarded,
        ));
    }
    if let Some(toggle) = actions.pins.clone().filter(|_| !bare) {
        let id = c.id.clone();
        let pinned = state.pins.get(&c.id).map_or(0, Vec::len);
        let label = if pinned > 0 {
            t!(&l, "header-pins-count", count = pinned).into_owned()
        } else {
            t!(&l, "header-pins").into_owned()
        };
        row = row.child(guard(
            if pinned > 0 {
                text_button(
                    "header-pins",
                    pinned.to_string(),
                    label.clone().into(),
                    Icon::new(IconName::Pin)
                        .size(themes::metrics::ICON_SIZE_LG)
                        .color(colors.text_muted)
                        .into_any_element(),
                    colors,
                    move |window, cx| toggle(&id, window, cx),
                )
                .text_color(colors.text_muted)
                .tooltip(crate::reactions::tooltip_view(label))
            } else {
                button(
                    "header-pins",
                    IconName::Pin,
                    label,
                    false,
                    None,
                    Box::new(move |window, cx| toggle(&id, window, cx)),
                )
            },
            guarded,
        ));
    }
    if let Some(open) = actions.notify_menu.clone().filter(|_| !bare) {
        let level = state.prefs_for(&c.id).map(|p| p.level).unwrap_or_default();
        let quiet = matches!(level, domain::NotifyLevel::Nothing);
        let id = c.id.clone();
        let label = match crate::conversation_menu::level_mark(level) {
            Some(_) => format!(
                "{}: {}",
                t!(&l, "header-notify").into_owned(),
                crate::conversation_menu::level_label(level, &l)
            ),
            None => t!(&l, "header-notify").into_owned(),
        };
        let anchor: Anchor = Anchor::default();
        let at = anchor.clone();
        row = row.child(guard(
            track_bounds(
                button(
                    "header-notify",
                    if quiet {
                        IconName::BellOff
                    } else {
                        IconName::Bell
                    },
                    label,
                    false,
                    None,
                    Box::new(move |window, cx| open(&id, menu_anchor(at.get()), window, cx)),
                ),
                anchor,
            ),
            guarded,
        ));
    }
    if let Some(toggle) = actions.details.clone().filter(|_| !bare) {
        let id = c.id.clone();
        row = row.child(guard(
            button(
                "header-details",
                IconName::Info,
                t!(&l, "header-details").into_owned(),
                actions.details_open,
                None,
                Box::new(move |window, cx| toggle(&id, window, cx)),
            ),
            guarded,
        ));
    }
    if let Some(open) = actions.more_menu.clone() {
        let id = c.id.clone();
        let anchor: Anchor = Anchor::default();
        let at = anchor.clone();
        row = row.child(guard(
            track_bounds(
                button(
                    "header-more",
                    IconName::MoreV,
                    t!(&l, "header-more").into_owned(),
                    false,
                    None,
                    Box::new(move |window, cx| open(&id, menu_anchor(at.get()), window, cx)),
                ),
                anchor,
            ),
            guarded,
        ));
    }
    // A narrow pill with two marks gives the chevron's place to the second.
    let chevron = !actions.width.is_some_and(|w| {
        crate::call_pill::header_is_bare(w)
            || (actions.call_two_marks && crate::call_pill::header_is_narrow(w))
    });
    row = row.children(
        actions
            .call
            .clone()
            .map(|pill| crate::call_pill::header_row_slot(pill, chevron, actions.call_two_marks)),
    );
    let tab = |which: ConversationTab, id: &'static str, icon: IconName, label: String| {
        let on = actions.tab == which;
        let text = if on { colors.text } else { colors.text_muted };
        let el = div()
            .id(id)
            .debug_selector(move || id.to_string())
            .flex()
            .items_center()
            .gap(themes::metrics::SPACE_3)
            .h_full()
            .px(themes::metrics::SPACE_1)
            .border_b(themes::metrics::border_width_strong())
            .border_color(if on {
                tokens.signal
            } else {
                gpui::transparent_black()
            })
            .text_size(themes::metrics::font_size_sm())
            .font_weight(if on {
                themes::metrics::font_weight_semibold()
            } else {
                themes::metrics::font_weight_medium()
            })
            .text_color(text)
            .child(
                Icon::new(icon)
                    .size(themes::metrics::ICON_SIZE_BASE)
                    .color(text),
            )
            .child(label);
        match actions.switch_tab.clone() {
            Some(switch) => crate::controls::on_activate_app(
                el.cursor_pointer()
                    .tab_stop(true)
                    .focusable()
                    .focus_visible(crate::controls::focus_style(colors)),
                move |window, cx| switch(which, window, cx),
            ),
            None => el,
        }
    };
    let mut tabs = div()
        .debug_selector(|| "header-tabs".into())
        .flex()
        .items_center()
        // The board: 4 px between tabs plus a 16 px margin after each.
        .gap(themes::metrics::SPACE_7)
        .flex_none()
        .h(themes::metrics::LAYOUT_TAB_HEIGHT)
        .px(themes::metrics::SPACE_7)
        .bg(colors.surface_background)
        .border_b(themes::metrics::border_width_hairline())
        .border_color(tokens.border_subtle)
        .child(tab(
            ConversationTab::Messages,
            "header-tab-messages",
            IconName::Message,
            t!(&l, "header-tab-messages").into_owned(),
        ));
    if actions.switch_tab.is_some() {
        tabs = tabs.child(tab(
            ConversationTab::Files,
            "header-tab-files",
            IconName::Layers,
            t!(&l, "header-tab-files").into_owned(),
        ));
    }
    if actions.switch_tab.is_some() && actions.canvas {
        tabs = tabs.child(tab(
            ConversationTab::Canvas,
            "header-tab-canvas",
            IconName::File,
            t!(&l, "header-tab-canvas").into_owned(),
        ));
    }
    if let Some(bookmarks) = &actions.bookmarks {
        // The board puts the conversation's bookmarks in the tab row, past a
        // short rule, as plain links rather than chips.
        tabs = tabs.child(
            div()
                .debug_selector(|| "header-tabs-divider".into())
                .flex_none()
                .w(themes::metrics::border_width_hairline())
                .h(themes::metrics::SPACE_6)
                .mr(themes::metrics::SPACE_4)
                .bg(colors.border),
        );
        // One line: links past the pane's edge are clipped, never wrapped
        // under the tabs.
        tabs = tabs.child(
            div()
                .flex_1()
                .min_w_0()
                .overflow_hidden()
                .child(bookmarks()),
        );
    }
    div()
        .flex()
        .flex_col()
        .flex_none()
        .w_full()
        .child(row)
        .when(has_tabs(c), |d| d.child(tabs))
        .into_any_element()
}

/// The names the header's avatar stack shows (at most [`STACK_MAX`]) and whether
/// they are recent authors rather than the member list.
fn people_for_stack(
    state: &WorkspaceState,
    c: &Conversation,
) -> (Vec<(String, Option<domain::ImageRef>)>, bool) {
    let (people, recent) = crate::channel_details::recent_people(state, c, STACK_MAX);
    let names = people
        .iter()
        .filter_map(|u| state.members.get(u))
        .filter_map(|m| {
            crate::sidebar::best_name(m).map(|n| {
                (
                    n.to_string(),
                    m.avatar_for(themes::metrics::LAYOUT_AVATAR_THREAD.as_f32())
                        .cloned(),
                )
            })
        })
        .collect();
    (names, recent)
}

#[cfg(test)]
mod tests {
    #[gpui::test]
    fn join_reads_on_the_success_green_with_a_light_accent(cx: &mut gpui::TestAppContext) {
        use themes::ActiveTheme as _;
        crate::app_controls::tests::light_accent(cx);
        let mut join = cx.update(|cx| live_call_join(cx.theme(), "Join".into(), |_, _| {}));
        let success = cx.update(|cx| cx.theme().status().success);
        let ink = join.style().text.color.expect("text colour");
        let ratio = themes::contrast(ink, success);
        assert!(ratio >= 4.5, "{ratio}");
    }

    use super::*;
    use domain::{ConversationId, ProviderExt};
    use settings::WorkspaceKey;
    use std::sync::Arc;

    fn conv(kind: ConversationKind, name: &str) -> Conversation {
        Conversation {
            id: ConversationId(Arc::from("C1")),
            kind,
            name: Arc::from(name),
            peer: None,
            is_member: true,
            is_archived: false,
            is_open: true,
            is_muted: false,
            last_read: None,
            latest: None,
            unread: false,
            mentions: 0,
            thread_mentions: 0,
            participants: Arc::from([]),
            member_ids: Arc::from([]),
            topic: Default::default(),
            member_count: None,
            purpose: Default::default(),
            ext: ProviderExt::none(),
            external: false,
        }
    }

    fn en() -> i18n::Localizer {
        let pref = i18n::LocalePref::Code("en".parse().unwrap());
        i18n::Localizer::new(
            i18n::chain(&pref, &[], i18n::LocaleSet::embedded()),
            &[crate::catalog()],
        )
        .unwrap()
    }

    fn state() -> WorkspaceState {
        WorkspaceState::new(WorkspaceKey::new("fake", "w1"), 10)
    }

    #[test]
    fn direct_header_shows_the_peers_presence() {
        let mut d = conv(ConversationKind::Direct, "ana");
        d.peer = Some(domain::UserId(Arc::from("U1")));
        let mut st = state();
        assert_eq!(header_info(&st, &d, &en()).presence, None);
        st.presence.insert(domain::UserId(Arc::from("U1")), true);
        assert_eq!(header_info(&st, &d, &en()).presence, Some(true));
        let c = conv(ConversationKind::Channel, "general");
        assert_eq!(header_info(&st, &c, &en()).presence, None);
    }

    #[test]
    fn direct_header_line_has_presence_local_time_and_status() {
        let peer = domain::UserId(Arc::from("U1"));
        let mut d = conv(ConversationKind::Direct, "aiko");
        d.peer = Some(peer.clone());
        let mut st = state();
        // 2026-11-15 09:42 UTC is 18:42 in Tokyo.
        let now = jiff::Timestamp::from_second(1_794_735_720).unwrap();
        let sub = |st: &WorkspaceState| dm_subtitle(st, &d, now, settings::Clock::H24, &en());
        assert_eq!(sub(&st), None);
        st.presence.insert(peer.clone(), false);
        let status = domain::Status {
            emoji: Some(domain::EmojiRef {
                shortcode: Arc::from("headphones"),
                unicode: Some(Arc::from("\u{1f3a7}")),
                skin_tone: None,
            }),
            text: Arc::from("Reviewing baselines"),
            expires: None,
        };
        st.members.insert(
            peer.clone(),
            domain::Member {
                id: peer.clone(),
                display_name: Arc::from("Aiko"),
                real_name: Arc::from("Aiko Tanaka"),
                handle: Arc::from("aiko"),
                is_bot: false,
                deleted: false,
                status: Some(status),
                title: None,
                tz: None,
                avatar: None,
                ext: domain::ProviderExt::none(),
                external: false,
                org: None,
                details: None,
            },
        );
        assert_eq!(
            sub(&st).as_deref(),
            Some("Away \u{b7} \u{1f3a7} Reviewing baselines")
        );
        st.profiles.insert(
            peer.clone(),
            domain::Profile {
                user: peer.clone(),
                display_name: Arc::from("Aiko"),
                own_display_name: Default::default(),
                real_name: Arc::from("Aiko Tanaka"),
                title: None,
                pronouns: None,
                tz: Some(Arc::from("Asia/Tokyo")),
                status: None,
                email: None,
                phone: None,
                fields: Vec::new(),
                image: None,
                is_bot: false,
                deleted: false,
            },
        );
        assert_eq!(
            sub(&st).as_deref(),
            Some("Away \u{b7} 18:42 local time (Tokyo) \u{b7} \u{1f3a7} Reviewing baselines")
        );
        // A channel has no such line.
        let c = conv(ConversationKind::Channel, "general");
        assert_eq!(dm_subtitle(&st, &c, now, settings::Clock::H24, &en()), None);
    }

    #[test]
    fn channel_header_has_hash_topic_and_count() {
        let mut c = conv(ConversationKind::Channel, "general");
        c.topic = Arc::from("  Company news ");
        c.member_count = Some(42);
        let i = header_info(&state(), &c, &en());
        assert_eq!(i.title, "# general");
        assert_eq!(i.topic, "Company news");
        assert_eq!(i.member_count, Some(42));
    }

    #[test]
    fn a_direct_message_header_has_no_tab_row() {
        let short = themes::metrics::LAYOUT_HEADER_DM;
        assert_eq!(short.as_f32(), 60.0);
        let d = conv(ConversationKind::Direct, "ana");
        let g = conv(ConversationKind::Group, "team");
        let c = conv(ConversationKind::Channel, "general");
        assert!(!has_tabs(&d));
        assert!(!has_tabs(&g));
        assert!(has_tabs(&c));
        assert_eq!(total_height(&d), short);
        assert_eq!(total_height(&g), short);
        assert_eq!(total_height(&c), TOTAL_HEIGHT);
    }

    #[test]
    fn private_channel_has_lock_and_dm_has_no_count() {
        let c = conv(ConversationKind::PrivateChannel, "secret");
        assert_eq!(header_info(&state(), &c, &en()).title, "\u{1F512} secret");
        let mut d = conv(ConversationKind::Direct, "ana");
        d.member_count = Some(2);
        let i = header_info(&state(), &d, &en());
        assert_eq!((i.title.as_str(), i.member_count), ("ana", None));
    }

    #[test]
    fn group_count_is_exact_when_the_members_are_listed() {
        let mut g = conv(ConversationKind::Group, "x");
        g.participants = Arc::from([Arc::<str>::from("a"), Arc::from("b"), Arc::from("me")]);
        assert_eq!(header_info(&state(), &g, &en()).member_count, Some(4));
        g.member_ids = Arc::from([
            domain::UserId(Arc::from("U1")),
            domain::UserId(Arc::from("U2")),
            domain::UserId(Arc::from("U3")),
        ]);
        assert_eq!(header_info(&state(), &g, &en()).member_count, Some(3));
    }

    #[test]
    fn group_count_counts_self_once_when_the_participants_list_self() {
        let mut g = conv(ConversationKind::Group, "x");
        g.participants = Arc::from([Arc::<str>::from("a"), Arc::from("b"), Arc::from("me")]);
        let mut st = state();
        let uid = domain::UserId(Arc::from("U9"));
        st.members.insert(
            uid.clone(),
            domain::Member {
                id: uid.clone(),
                display_name: Arc::from("Me"),
                real_name: Arc::from("Me"),
                handle: Arc::from("me"),
                is_bot: false,
                deleted: false,
                status: None,
                title: None,
                tz: None,
                avatar: None,
                ext: domain::ProviderExt::none(),
                external: false,
                org: None,
                details: None,
            },
        );
        st.self_user = Some(uid);
        assert_eq!(header_info(&st, &g, &en()).member_count, Some(3));
        g.participants = Arc::from([Arc::<str>::from("a"), Arc::from("b")]);
        assert_eq!(header_info(&st, &g, &en()).member_count, Some(3));
    }
}
