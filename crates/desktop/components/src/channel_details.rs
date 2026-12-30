//! The channel details panel: a right-hand panel with the About, Members and
//! Settings tabs of the open conversation. It reads what the store holds and
//! writes the notification preferences; with channel admin it asks its host to
//! edit, leave, archive or add people (`ChannelDetailsEvent::Edit`, `Leave`,
//! `Archive`, `Invite`).

use std::collections::HashSet;
use std::rc::Rc;
use std::sync::Arc;

use domain::{
    ContentParser, Conversation, ConversationId, ConversationKind, ConversationPrefs, NotifyLevel,
    PlainParser, UserId, WorkspaceState,
};
use gpui::{
    AnyElement, App, Context, Entity, EventEmitter, FocusHandle, Focusable, IntoElement,
    KeyDownEvent, Render, SharedString, Subscription, Window, div, prelude::*,
};
use i18n::{Localizer, Translate as _};
use themes::{ActiveTheme as _, parla_tokens};

use crate::controls::{field_frame, icon_button};
use crate::icon::{Icon, IconName};
use crate::notify_menu::NotifyControls;
use crate::text_input::{TextInput, TextInputEvent};

/// Key context of the panel.
pub const KEY_CONTEXT: &str = "ChannelDetails";

/// Rows the members tab draws at most (a channel can hold thousands of people).
const MEMBER_ROWS_MAX: usize = 200;

/// What the panel needs from the session, so `components` does not depend on `parla`.
pub trait ChannelDetailsSource: NotifyControls {
    /// The workspace the panel reads conversations, members, presence and pins from.
    fn details_state(&self) -> &WorkspaceState;
    /// The conversation the panel describes: the one open in the window.
    fn details_conversation(&self) -> Option<&ConversationId>;
    /// The provider's markup parser, so a topic reads as text, not as markup.
    fn details_content(&self) -> Arc<dyn ContentParser> {
        Arc::new(PlainParser)
    }
    /// Whether the open conversation can be edited and people added to it
    /// (a channel the user is in, with a provider that has channel admin).
    fn details_can_admin(&self) -> bool {
        false
    }
    /// The open conversation's web link, for "Copy channel link"; `None`
    /// hides the row.
    fn details_link(&self) -> Option<String> {
        None
    }
    /// The member menu's Message: opens the direct message with `user`
    /// (shown when one exists or the provider can open one).
    fn details_message(&mut self, _user: UserId, _cx: &mut App) {}
    /// The member menu's View profile: shows `user`'s profile.
    fn details_profile(&mut self, _user: UserId, _cx: &mut App) {}
    /// Whether the member menu offers Remove from channel for `user`.
    fn details_can_remove(&self, _user: &UserId) -> bool {
        false
    }
    /// Whether the provider can list everyone in the open conversation: the
    /// Members tab then offers Show all members while it holds only part.
    fn details_can_list_members(&self) -> bool {
        false
    }
    /// Show all members: asks the provider for the open conversation's
    /// whole member list (it arrives as a session change).
    fn details_load_members(&mut self, _cx: &mut App) {}
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum DetailsTab {
    #[default]
    About,
    Members,
    Settings,
}

/// What the panel tells its host.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ChannelDetailsEvent {
    /// Esc or the close button: the host removes the panel.
    Close,
    /// The About tab's Edit: the host opens the edit dialog.
    Edit,
    /// The Members tab's Add people: the host opens the invite dialog.
    Invite,
    /// The About tab's Leave channel: the host asks before leaving.
    Leave,
    /// The Settings tab's Archive channel: the host asks before archiving.
    Archive,
    /// The header's pop-out button: the host opens the conversation in a
    /// window of its own.
    PopOut,
    /// The Starred quick action: the host stars or unstars the conversation.
    ToggleStar,
    /// The Live call quick action: the host starts or joins the live call.
    LiveCall,
    /// The About links card's Files row: the host shows the Files tab.
    Files,
    /// The About links card's Pinned messages row: the host opens the pins.
    Pins,
    /// The member menu's Remove from channel: the host asks before removing.
    RemoveMember(UserId),
}

/// What a member menu row does.
#[derive(Clone, Copy, PartialEq, Eq)]
enum MemberAction {
    Message,
    Profile,
    Remove,
}

/// One person in the members tab.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MemberRow {
    pub id: UserId,
    /// The name, with " (you)" for the signed-in user.
    pub name: String,
    /// The job title, when their profile is loaded and has one.
    pub title: Option<String>,
    /// Active (`Some(true)`) or away; `None` while presence is unknown.
    pub active: Option<bool>,
    pub bot: bool,
    /// The signed-in user.
    pub you: bool,
    /// The person's picture (initials while it loads and when there is none).
    pub avatar: Option<domain::ImageRef>,
    /// `name` in lower case, made once when the row is built: the sort and the
    /// filter compare it instead of lowercasing per comparison. Shared, so a
    /// cloned row allocates nothing for it.
    name_key: Arc<str>,
    /// `title` in lower case, for the filter.
    title_key: Option<Arc<str>>,
}

/// The members tab's people.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct MemberList {
    pub rows: Vec<MemberRow>,
    /// People before the filter (`rows` after it, in the panel).
    pub total: usize,
    /// The provider did not list the members: these are the people who wrote in
    /// the messages Parla holds.
    pub recent: bool,
}

/// The people of a conversation: the listed members, else the authors of the
/// messages held, newest first (the flag says which).
pub fn conversation_people(state: &WorkspaceState, c: &Conversation) -> (Vec<UserId>, bool) {
    if !c.member_ids.is_empty() {
        return (c.member_ids.to_vec(), false);
    }
    if c.kind == ConversationKind::Direct {
        return (c.peer.iter().cloned().collect(), false);
    }
    let mut seen = HashSet::new();
    let people = state
        .windows
        .get(&c.id)
        .map(|w| {
            w.messages()
                .iter()
                .rev()
                .filter_map(|m| m.author.clone())
                .filter(|a| seen.insert(a.clone()))
                .collect()
        })
        .unwrap_or_default();
    (people, true)
}

/// At most `limit` people to show as avatars, other than the signed-in user: the
/// listed members, else the latest authors of the messages held, newest first.
/// The flag says the people are recent authors, not the member list. Stops
/// after `limit`, so a channel of thousands costs the same as one of three.
pub fn recent_people(
    state: &WorkspaceState,
    c: &Conversation,
    limit: usize,
) -> (Vec<UserId>, bool) {
    let me = state.self_user.as_ref();
    let usable = |u: &UserId| Some(u) != me && state.members.get(u).is_some_and(|m| !m.deleted);
    if !c.member_ids.is_empty() {
        let people = c
            .member_ids
            .iter()
            .filter(|u| usable(u))
            .take(limit)
            .cloned();
        return (people.collect(), false);
    }
    if c.kind == ConversationKind::Direct {
        return (
            c.peer.iter().filter(|u| usable(u)).cloned().collect(),
            false,
        );
    }
    let mut out: Vec<UserId> = Vec::with_capacity(limit);
    if let Some(w) = state.windows.get(&c.id) {
        for a in w.messages().iter().rev().filter_map(|m| m.author.as_ref()) {
            if out.len() == limit {
                break;
            }
            if usable(a) && !out.contains(a) {
                out.push(a.clone());
            }
        }
    }
    (out, true)
}

/// The members tab's rows: you first, then active people, then by name.
pub fn member_rows(state: &WorkspaceState, c: &Conversation, l: &Localizer) -> MemberList {
    let (people, recent) = conversation_people(state, c);
    let mut rows: Vec<MemberRow> = people
        .into_iter()
        .filter_map(|id| {
            let m = state.members.get(&id)?;
            if m.deleted {
                return None;
            }
            let base = crate::sidebar::best_name(m)
                .map(|n| n.to_string())
                .unwrap_or_else(|| domain::sidebar::unknown_name(l));
            let you = state.self_user.as_ref() == Some(&id);
            let name = if you {
                t!(l, "details-you", name = base).into_owned()
            } else {
                base
            };
            let title = state
                .profiles
                .get(&id)
                .and_then(|p| p.title.as_deref())
                .filter(|t| !t.is_empty());
            Some(MemberRow {
                name_key: name.to_lowercase().into(),
                title_key: title.map(|t| t.to_lowercase().into()),
                title: title.map(str::to_string),
                active: state.presence.get(&id).copied(),
                bot: m.is_bot,
                you,
                avatar: m.avatar_for(themes::metrics::SPACE_9.as_f32()).cloned(),
                name,
                id,
            })
        })
        .collect();
    let me = state.self_user.as_ref();
    // One key per row (the lower-case name is shared, not copied); stable, so
    // equal names keep the provider's order.
    rows.sort_by_cached_key(|r| {
        (
            Some(&r.id) != me,
            r.active != Some(true),
            r.name_key.clone(),
        )
    });
    MemberList {
        total: rows.len(),
        rows,
        recent,
    }
}

/// The rows whose name or title contains `query`, ignoring case; a blank query
/// keeps every row.
pub fn filter_members<'a>(rows: &'a [MemberRow], query: &str) -> Vec<&'a MemberRow> {
    let q = query.trim();
    if q.is_empty() {
        return rows.iter().collect();
    }
    let q = q.to_lowercase();
    rows.iter()
        .filter(|r| {
            r.name_key.contains(q.as_str())
                || r.title_key.as_ref().is_some_and(|t| t.contains(q.as_str()))
        })
        .collect()
}

/// What the About tab shows.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DetailsAbout {
    pub name: String,
    pub kind: ConversationKind,
    /// The topic as text; `None` when there is none.
    pub topic: Option<String>,
    /// The description; `None` when there is none or it is not known.
    pub purpose: Option<String>,
    /// The Edit and Add people buttons show.
    pub can_edit: bool,
    pub members: Option<u32>,
    /// Pinned messages, when the pins are loaded.
    pub pins: Option<usize>,
    /// The conversation is starred.
    pub starred: bool,
    /// The provider has live calls: the Live call quick action shows.
    pub live_calls: bool,
    /// The level the conversation notifies at (`Default` resolved to the
    /// settings level).
    pub level: NotifyLevel,
    /// The web link for "Copy channel link".
    pub link: Option<String>,
}

pub struct ChannelDetailsPanel<S: ChannelDetailsSource + 'static> {
    session: Entity<S>,
    tab: DetailsTab,
    query: String,
    /// The conversation the panel describes; a change resets the tab and query.
    current: Option<ConversationId>,
    /// The rows of the members tab for the current query, built once per
    /// session change (one entry, so the cache is bounded).
    rows: std::cell::RefCell<Option<Rc<MemberList>>>,
    input: Entity<TextInput>,
    focus: FocusHandle,
    /// The member whose options menu is open.
    member_menu: Option<UserId>,
    /// A press outside just closed this person's menu, so the click on their
    /// button that follows must not reopen it.
    member_menu_just_closed: crate::menu_toggle::JustClosed<UserId>,
    /// The open member menu's first row, focused when it opens.
    menu_focus: FocusHandle,
    /// Show all members was pressed for the current conversation: the link
    /// stays hidden while the list is on its way.
    members_asked: bool,
    _subs: Vec<Subscription>,
}

impl<S: ChannelDetailsSource + 'static> EventEmitter<ChannelDetailsEvent>
    for ChannelDetailsPanel<S>
{
}

impl<S: ChannelDetailsSource + 'static> Focusable for ChannelDetailsPanel<S> {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl<S: ChannelDetailsSource + 'static> ChannelDetailsPanel<S> {
    pub fn new(session: Entity<S>, cx: &mut Context<Self>) -> Self {
        let input = cx.new(|cx| {
            let mut i = TextInput::new(cx);
            i.set_single_line(true);
            i
        });
        let on_input = cx.subscribe(&input, |this, input, _: &TextInputEvent, cx| {
            let text = input.read(cx).text().to_string();
            if text != this.query {
                this.query = text;
                *this.rows.borrow_mut() = None;
                cx.notify();
            }
        });
        let on_session = cx.observe(&session, |this, _, cx| {
            this.session_changed(cx);
            cx.notify();
        });
        let current = session.read(cx).details_conversation().cloned();
        Self {
            session,
            tab: DetailsTab::About,
            query: String::new(),
            current,
            rows: std::cell::RefCell::new(None),
            input,
            focus: cx.focus_handle(),
            member_menu: None,
            member_menu_just_closed: Default::default(),
            menu_focus: cx.focus_handle(),
            members_asked: false,
            _subs: vec![on_input, on_session],
        }
    }

    /// The session changed: the members are rebuilt on the next paint, and a
    /// different conversation starts over on About with an empty filter.
    fn session_changed(&mut self, cx: &mut Context<Self>) {
        *self.rows.borrow_mut() = None;
        let now = self.session.read(cx).details_conversation().cloned();
        if now != self.current {
            self.current = now;
            self.tab = DetailsTab::About;
            self.member_menu = None;
            self.members_asked = false;
            if !self.query.is_empty() {
                self.query.clear();
                self.input.update(cx, |i, cx| i.set_text("", cx));
            }
        }
    }

    pub fn tab(&self) -> DetailsTab {
        self.tab
    }

    pub fn set_tab(&mut self, tab: DetailsTab, cx: &mut Context<Self>) {
        self.tab = tab;
        self.member_menu = None;
        cx.notify();
    }

    /// The member whose options menu is open.
    pub fn member_menu(&self) -> Option<&UserId> {
        self.member_menu.as_ref()
    }

    /// Opens the options menu of `user` (closes it when it is already open).
    pub fn toggle_member_menu(
        &mut self,
        user: UserId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.member_menu_just_closed.take(&user) {
            return;
        }
        if self.member_menu.as_ref() == Some(&user) {
            self.close_member_menu(cx);
            return;
        }
        self.member_menu = Some(user);
        window.focus(&self.menu_focus, cx);
        cx.notify();
    }

    /// Shows the options menu of `user` without moving the focus (a still
    /// capture of the open menu).
    pub fn show_member_menu(&mut self, user: UserId, cx: &mut Context<Self>) {
        self.member_menu = Some(user);
        cx.notify();
    }

    fn close_member_menu(&mut self, cx: &mut Context<Self>) {
        if self.member_menu.take().is_some() {
            cx.notify();
        }
    }

    /// Whether the member menu offers Message for `user`: not yourself, and a
    /// direct message exists or the provider can open one.
    fn can_message(&self, user: &UserId, cx: &App) -> bool {
        let st = self.session.read(cx).details_state();
        st.self_user.as_ref() != Some(user)
            && (st.caps.open_direct
                || st
                    .conversations
                    .values()
                    .any(|c| c.kind == ConversationKind::Direct && c.peer.as_ref() == Some(user)))
    }

    fn pick_member_action(&mut self, action: MemberAction, cx: &mut Context<Self>) {
        let Some(user) = self.member_menu.take() else {
            return;
        };
        cx.notify();
        match action {
            MemberAction::Message => self.session.update(cx, |s, cx| s.details_message(user, cx)),
            MemberAction::Profile => self.session.update(cx, |s, cx| s.details_profile(user, cx)),
            MemberAction::Remove => cx.emit(ChannelDetailsEvent::RemoveMember(user)),
        }
    }

    /// Sets the members filter (the field is typed into in the app).
    pub fn set_query(&mut self, q: &str, cx: &mut Context<Self>) {
        self.query = q.to_string();
        *self.rows.borrow_mut() = None;
        self.input.update(cx, |i, cx| i.set_text(q, cx));
        cx.notify();
    }

    fn conversation<'a>(&self, cx: &'a App) -> Option<(&'a S, &'a Conversation)> {
        let s = self.session.read(cx);
        let c = s
            .details_state()
            .conversations
            .get(s.details_conversation()?)?;
        Some((s, c))
    }

    /// The members tab as it is painted: the rows the filter keeps. Built once
    /// per session change or query change and kept (one entry).
    fn shown(&self, cx: &App) -> Rc<MemberList> {
        if let Some(list) = self.rows.borrow().as_ref() {
            return list.clone();
        }
        let list = match self.conversation(cx) {
            Some((s, c)) => {
                let all = member_rows(s.details_state(), c, cx.localizer());
                MemberList {
                    total: all.rows.len(),
                    recent: all.recent,
                    rows: filter_members(&all.rows, &self.query)
                        .into_iter()
                        .cloned()
                        .collect(),
                }
            }
            None => MemberList::default(),
        };
        let list = Rc::new(list);
        *self.rows.borrow_mut() = Some(list.clone());
        list
    }

    /// The members the filter keeps.
    pub fn visible_members(&self, cx: &App) -> Vec<MemberRow> {
        self.shown(cx).rows.clone()
    }

    /// What the About tab shows; `None` when no conversation is open.
    pub fn about(&self, cx: &App) -> Option<DetailsAbout> {
        let (s, c) = self.conversation(cx)?;
        let st = s.details_state();
        let l = cx.localizer();
        // The header's own title and count: no walk over the members.
        let info = crate::header::header_info(st, c, l);
        let name = match c.kind {
            ConversationKind::Channel => info.title.strip_prefix("# "),
            ConversationKind::PrivateChannel => info.title.strip_prefix("\u{1F512} "),
            _ => None,
        }
        .unwrap_or(&info.title)
        .to_string();
        let topic = s.details_content().parse_text(c.topic.trim()).plain_text();
        Some(DetailsAbout {
            name,
            kind: c.kind,
            topic: Some(topic.trim().to_string()).filter(|t| !t.is_empty()),
            purpose: Some(c.purpose.trim().to_string()).filter(|t| !t.is_empty()),
            can_edit: s.details_can_admin(),
            members: info.member_count,
            pins: st.pins.get(&c.id).map(Vec::len),
            starred: st.starred.contains(&c.id),
            live_calls: st.caps.live_calls,
            level: match s.conversation_prefs(&c.id).level {
                NotifyLevel::Default => crate::notify_menu::default_level(cx),
                l => l,
            },
            link: s.details_link(),
        })
    }

    pub fn close(&mut self, cx: &mut Context<Self>) {
        cx.emit(ChannelDetailsEvent::Close);
    }

    fn on_key_down(&mut self, ev: &KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        if ev.keystroke.key == "escape" {
            self.close(cx);
            cx.stop_propagation();
        }
    }

    fn set_prefs(
        &mut self,
        f: impl Fn(ConversationPrefs) -> ConversationPrefs,
        cx: &mut Context<Self>,
    ) {
        let Some(id) = self.session.read(cx).details_conversation().cloned() else {
            return;
        };
        let p = self.session.read(cx).conversation_prefs(&id);
        let next = f(p);
        self.session
            .update(cx, |s, cx| s.set_conversation_prefs(id, next, cx));
    }
}

/// A grouped card: rows split by hairlines on the surface ground.
fn card(theme: &themes::Theme) -> gpui::Div {
    div()
        .flex()
        .flex_col()
        .rounded(themes::metrics::radius_lg())
        .border(themes::metrics::border_width_hairline())
        .border_color(theme.colors().border)
        .bg(theme.colors().surface_background)
}

/// A labelled value row of a card; `edit` adds the board's inline "Edit"
/// link under the value (it asks the host for the edit dialog).
fn info_row<S: ChannelDetailsSource + 'static>(
    id: &'static str,
    label: String,
    value: String,
    edit: Option<(&'static str, String)>,
    last: bool,
    theme: &themes::Theme,
    cx: &Context<ChannelDetailsPanel<S>>,
) -> gpui::Div {
    let tokens = parla_tokens(theme);
    let colors = *theme.colors();
    div()
        .flex()
        .flex_col()
        .gap(themes::metrics::SPACE_1)
        .px(themes::metrics::SPACE_6)
        .py(themes::metrics::SPACE_5)
        .when(!last, |d| {
            d.border_b(themes::metrics::border_width_hairline())
                .border_color(tokens.border_subtle)
        })
        .child(
            div()
                .text_size(themes::metrics::font_size_xs())
                .font_weight(themes::metrics::font_weight_semibold())
                .text_color(colors.text_muted)
                .child(label),
        )
        .child(
            div()
                .id(id)
                .debug_selector(move || id.to_string())
                .text_size(themes::metrics::font_size_sm())
                .child(value),
        )
        .when_some(edit, |d, (edit_id, text)| {
            d.child(
                div().flex().child(crate::controls::on_activate(
                    div()
                        .id(edit_id)
                        .debug_selector(move || edit_id.to_string())
                        .cursor_pointer()
                        .rounded(themes::metrics::radius_xs())
                        .tab_stop(true)
                        .focusable()
                        .focus_visible(crate::controls::focus_style(&colors))
                        .text_size(themes::metrics::font_size_xs())
                        .text_color(colors.text_accent)
                        .child(text),
                    cx,
                    |_, _, cx| cx.emit(ChannelDetailsEvent::Edit),
                )),
            )
        })
}

/// A row of the About links card: an icon, a label and a muted count, the
/// whole row a target.
#[allow(clippy::too_many_arguments)]
fn link_row<S: ChannelDetailsSource + 'static>(
    id: &'static str,
    icon: IconName,
    label: String,
    count: Option<String>,
    last: bool,
    theme: &themes::Theme,
    cx: &Context<ChannelDetailsPanel<S>>,
    f: impl Fn(&mut ChannelDetailsPanel<S>, &mut Window, &mut Context<ChannelDetailsPanel<S>>) + 'static,
) -> gpui::Stateful<gpui::Div> {
    let glyph = Icon::new(icon)
        .size(themes::metrics::ICON_SIZE_MD)
        .color(theme.colors().text_muted)
        .into_any_element();
    link_row_with(id, glyph, label, count, last, theme, cx, f)
}

/// [`link_row`] with the leading glyph supplied (the copy row swaps its icon
/// for a check).
#[allow(clippy::too_many_arguments)]
fn link_row_with<S: ChannelDetailsSource + 'static>(
    id: &'static str,
    glyph: gpui::AnyElement,
    label: String,
    count: Option<String>,
    last: bool,
    theme: &themes::Theme,
    cx: &Context<ChannelDetailsPanel<S>>,
    f: impl Fn(&mut ChannelDetailsPanel<S>, &mut Window, &mut Context<ChannelDetailsPanel<S>>) + 'static,
) -> gpui::Stateful<gpui::Div> {
    let tokens = parla_tokens(theme);
    let colors = *theme.colors();
    let hover = colors.element_hover;
    crate::controls::on_activate(
        div()
            .id(id)
            .debug_selector(move || id.to_string())
            .flex()
            .items_center()
            .gap(themes::metrics::SPACE_4)
            .px(themes::metrics::SPACE_6)
            .py(themes::metrics::SPACE_5)
            .cursor_pointer()
            .tab_stop(true)
            .focusable()
            .focus_visible(crate::controls::focus_style(&colors))
            .hover(move |d| d.bg(hover))
            .when(!last, |d| {
                d.border_b(themes::metrics::border_width_hairline())
                    .border_color(tokens.border_subtle)
            })
            .child(glyph)
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .text_size(themes::metrics::font_size_sm())
                    .child(label),
            )
            .children(count.map(|n| {
                div()
                    .text_size(themes::metrics::font_size_xs())
                    .text_color(tokens.text_subtle)
                    .child(n)
            })),
        cx,
        f,
    )
}

/// The Copy link row's key in `copy_feedback`.
const COPY_LINK_KEY: &str = "details-about-copy-link";

/// The short name of a level on the quick action button.
fn level_short(level: NotifyLevel, l: &Localizer) -> String {
    match level {
        NotifyLevel::All | NotifyLevel::Default => t!(l, "details-quick-all"),
        NotifyLevel::Mentions => t!(l, "details-quick-mentions"),
        NotifyLevel::Nothing => t!(l, "details-quick-nothing"),
    }
    .into_owned()
}

/// A full-width outlined button in the danger colour with a leading icon (the
/// board's Leave channel and Archive channel).
fn danger_row_button(
    id: &'static str,
    icon: IconName,
    label: String,
    theme: &themes::Theme,
) -> gpui::Stateful<gpui::Div> {
    let danger = theme.status().error;
    crate::controls::button_frame(
        id,
        crate::controls::ButtonKind::Secondary,
        true,
        theme.colors(),
    )
    .w_full()
    .justify_start()
    .gap(themes::metrics::SPACE_3)
    .text_color(danger)
    .child(
        Icon::new(icon)
            .size(themes::metrics::ICON_SIZE_MD)
            .color(danger),
    )
    .child(label)
    .debug_selector(move || id.to_string())
}

impl<S: ChannelDetailsSource + 'static> ChannelDetailsPanel<S> {
    /// The quick actions under the header (board ChannelDetails): Starred,
    /// the notification level (opens Settings) and Live call.
    fn quick_actions(
        &self,
        about: &DetailsAbout,
        theme: &themes::Theme,
        l: &Localizer,
        cx: &Context<Self>,
    ) -> AnyElement {
        let colors = *theme.colors();
        let tokens = parla_tokens(theme);
        let action = |id: &'static str, icon: IconName, label: String, on: bool| {
            crate::controls::no_focus_on_click(
                crate::controls::button_frame(
                    id,
                    crate::controls::ButtonKind::Secondary,
                    true,
                    &colors,
                )
                .debug_selector(move || id.to_string())
                .flex_1()
                .min_w_0()
                .gap(themes::metrics::SPACE_3)
                .min_h(themes::metrics::LAYOUT_TITLEBAR_BUTTON)
                .px(themes::metrics::SPACE_4)
                .py(themes::metrics::SPACE_0)
                .rounded(themes::metrics::radius_sm())
                .text_size(themes::metrics::font_size_xs())
                .when(on, |d| {
                    d.bg(colors.accent_soft)
                        .border_color(colors.accent_soft)
                        .text_color(tokens.accent_soft_text)
                })
                .child(
                    Icon::new(icon)
                        .size(themes::metrics::ICON_SIZE_SM)
                        .color(if on {
                            tokens.accent_soft_text
                        } else {
                            colors.text_muted
                        }),
                )
                .child(
                    div()
                        .overflow_hidden()
                        .whitespace_nowrap()
                        .text_ellipsis()
                        .child(label),
                ),
            )
        };
        let star = if about.starred {
            t!(l, "details-quick-starred")
        } else {
            t!(l, "details-quick-star")
        }
        .into_owned();
        div()
            .debug_selector(|| "details-quick".into())
            .flex()
            .flex_none()
            .gap(themes::metrics::SPACE_4)
            .px(themes::metrics::SPACE_7)
            .pt(themes::metrics::SPACE_5)
            .child(crate::controls::on_activate(
                action("details-quick-star", IconName::Star, star, about.starred),
                cx,
                |_, _, cx| cx.emit(ChannelDetailsEvent::ToggleStar),
            ))
            .child(crate::controls::on_activate(
                action(
                    "details-quick-level",
                    if about.level == NotifyLevel::Nothing {
                        IconName::BellOff
                    } else {
                        IconName::Bell
                    },
                    level_short(about.level, l),
                    false,
                ),
                cx,
                |this, _, cx| this.set_tab(DetailsTab::Settings, cx),
            ))
            .when(about.live_calls, |d| {
                d.child(crate::controls::on_activate(
                    action(
                        "details-quick-live-call",
                        IconName::Phone,
                        t!(l, "details-quick-live-call").into_owned(),
                        false,
                    ),
                    cx,
                    |_, _, cx| cx.emit(ChannelDetailsEvent::LiveCall),
                ))
            })
            .into_any_element()
    }

    fn about_body(
        &self,
        about: &DetailsAbout,
        theme: &themes::Theme,
        l: &Localizer,
        cx: &Context<Self>,
    ) -> AnyElement {
        let topic = about
            .topic
            .clone()
            .unwrap_or_else(|| t!(l, "details-no-topic").into_owned());
        let edit = |id: &'static str| {
            about
                .can_edit
                .then(|| (id, t!(l, "details-edit").into_owned()))
        };
        // A description belongs to channels; groups and direct messages have none.
        let channel = matches!(
            about.kind,
            ConversationKind::Channel | ConversationKind::PrivateChannel
        );
        let mut rows = vec![info_row(
            "details-about-topic",
            t!(l, "details-topic").into_owned(),
            topic,
            edit("details-edit"),
            !channel,
            theme,
            cx,
        )];
        if channel {
            rows.push(info_row(
                "details-about-purpose",
                t!(l, "details-purpose").into_owned(),
                about
                    .purpose
                    .clone()
                    .unwrap_or_else(|| t!(l, "details-no-purpose").into_owned()),
                edit("details-edit-purpose"),
                true,
                theme,
                cx,
            ));
        }
        // The links card: Files, Pinned messages and Copy channel link.
        let mut links = vec![
            link_row(
                "details-about-files",
                IconName::File,
                t!(l, "details-files").into_owned(),
                None,
                false,
                theme,
                cx,
                |_, _, cx| cx.emit(ChannelDetailsEvent::Files),
            ),
            link_row(
                "details-about-pins",
                IconName::Pin,
                t!(l, "details-pins").into_owned(),
                about.pins.map(|n| n.to_string()),
                about.link.is_none(),
                theme,
                cx,
                |_, _, cx| cx.emit(ChannelDetailsEvent::Pins),
            ),
        ];
        if let Some(url) = about.link.clone() {
            // In-place feedback: the row says "Copied" instead of a toast.
            // The link is in the key: the mark stays with what it copied.
            let key = SharedString::from(format!("{COPY_LINK_KEY}:{url}"));
            let press_key = key.clone();
            let label = if channel {
                t!(l, "details-copy-channel-link")
            } else {
                t!(l, "details-copy-link")
            }
            .into_owned();
            links.push(
                link_row_with(
                    "details-about-copy-link",
                    crate::copy_feedback::glyph(
                        &key,
                        IconName::Copy,
                        themes::metrics::ICON_SIZE_MD,
                        theme.colors().text_muted,
                        theme.status().success,
                        cx,
                    ),
                    crate::copy_feedback::label(&key, label, cx).to_string(),
                    None,
                    true,
                    theme,
                    cx,
                    move |_, _, cx| {
                        crate::copy_feedback::copy(
                            press_key.clone(),
                            gpui::ClipboardItem::new_string(url.to_string()),
                            cx,
                        )
                    },
                )
                .children(crate::copy_feedback::live_region(&key, cx)),
            );
        }
        // A channel can be left (and archived) with channel admin; the About
        // tab carries the leave action, like the board's danger button.
        let can_leave = matches!(
            about.kind,
            ConversationKind::Channel | ConversationKind::PrivateChannel
        ) && self.session.read(cx).details_can_admin();
        div()
            .flex()
            .flex_col()
            .gap(themes::metrics::SPACE_5)
            .p(themes::metrics::SPACE_7)
            .child(card(theme).children(rows))
            .child(card(theme).overflow_hidden().children(links))
            .when(can_leave, |d| {
                d.child(div().flex().child(crate::controls::on_activate(
                    danger_row_button(
                        "details-leave",
                        IconName::Logout,
                        t!(l, "details-leave").into_owned(),
                        theme,
                    ),
                    cx,
                    |_, _, cx| cx.emit(ChannelDetailsEvent::Leave),
                )))
            })
            .into_any_element()
    }

    fn member_row(
        &self,
        r: &MemberRow,
        theme: &themes::Theme,
        l: &Localizer,
        options: &gpui::SharedString,
        cx: &Context<Self>,
    ) -> AnyElement {
        let colors = theme.colors();
        let tokens = parla_tokens(theme);
        let open = self.member_menu.as_ref() == Some(&r.id);
        let more = {
            let this = cx.entity();
            let user = r.id.clone();
            let sel = r.id.0.clone();
            crate::controls::icon_button(
                gpui::ElementId::Name(r.id.0.clone().into()),
                IconName::More,
                options.clone(),
                colors,
                move |window, cx| {
                    let user = user.clone();
                    this.update(cx, |p, cx| p.toggle_member_menu(user, window, cx))
                },
            )
            .debug_selector(move || format!("details-member-more-{sel}"))
        };
        div()
            // Each row's avatar needs its own accessibility id.
            .id(gpui::SharedString::from(r.id.0.clone()))
            .debug_selector(|| "details-member".into())
            .flex()
            .items_center()
            .gap(themes::metrics::SPACE_5)
            .h(themes::metrics::text_rows(
                themes::metrics::LAYOUT_MEMBER_ROW,
                &[
                    themes::metrics::font_size_md(),
                    themes::metrics::font_size_xs(),
                ],
            ))
            .px(themes::metrics::SPACE_4)
            .rounded(themes::metrics::radius_md())
            .hover(|d| d.bg(colors.element_hover))
            .child(
                div()
                    .relative()
                    .flex_none()
                    .child(crate::message_row::avatar_sized(
                        &r.name,
                        theme,
                        themes::metrics::SPACE_9,
                        r.avatar.as_ref(),
                    ))
                    .when_some(r.active, |d, active| {
                        d.child(
                            div()
                                .absolute()
                                .bottom(themes::metrics::SPACE_0)
                                .right(themes::metrics::SPACE_0)
                                .rounded(themes::metrics::radius_full())
                                .border(themes::metrics::border_width_strong())
                                .border_color(colors.surface_background)
                                .child(crate::sidebar::presence_dot(
                                    "details-member-presence",
                                    active,
                                    tokens.presence_active,
                                    tokens.presence_away,
                                )),
                        )
                    }),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_w_0()
                    .child(
                        div()
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .text_ellipsis()
                            .text_size(themes::metrics::font_size_md())
                            .font_weight(themes::metrics::font_weight_semibold())
                            .child(r.name.clone()),
                    )
                    .when_some(r.title.clone(), |d, t| {
                        d.child(
                            div()
                                .overflow_hidden()
                                .whitespace_nowrap()
                                .text_ellipsis()
                                .text_size(themes::metrics::font_size_xs())
                                .text_color(tokens.text_subtle)
                                .child(t),
                        )
                    }),
            )
            .when(r.bot, |d| {
                d.child(
                    div()
                        .flex_none()
                        .text_size(themes::metrics::font_size_xs())
                        .text_color(colors.text_muted)
                        .child(t!(l, "details-bot").into_owned()),
                )
            })
            .child(div().relative().flex_none().child(more).when(open, |d| {
                d.child(self.member_menu_view(&r.id, theme, l, cx))
            }))
            .into_any_element()
    }

    /// The open member menu, under its button and right-aligned with it:
    /// Message (when one can be sent), View profile and Remove from channel
    /// (when the host offers it). Every row is a tab
    /// stop with the focus ring; Escape or a press outside closes it.
    fn member_menu_view(
        &self,
        user: &UserId,
        theme: &themes::Theme,
        l: &Localizer,
        cx: &Context<Self>,
    ) -> impl IntoElement {
        let colors = *theme.colors();
        let danger = theme.status().error;
        let row =
            |id: &'static str, icon: IconName, label: String, text: gpui::Hsla, ic: gpui::Hsla| {
                div()
                    .id(id)
                    .debug_selector(move || id.to_string())
                    .flex()
                    .items_center()
                    .gap(themes::metrics::SPACE_4)
                    .h(themes::metrics::text_rows(
                        themes::metrics::LAYOUT_MENU_ROW,
                        &[themes::metrics::font_size_sm()],
                    ))
                    .px(themes::metrics::SPACE_4)
                    .rounded(themes::metrics::radius_sm())
                    .text_size(themes::metrics::font_size_sm())
                    .text_color(text)
                    .cursor_pointer()
                    .hover(|h| h.bg(colors.element_hover))
                    .focus_visible(crate::controls::focus_style(&colors))
                    .role(gpui::Role::MenuItem)
                    .aria_label(label.clone())
                    .child(
                        Icon::new(icon)
                            .size(themes::metrics::ICON_SIZE_MD)
                            .color(ic),
                    )
                    .child(div().min_w_0().truncate().child(label))
            };
        let message = self.can_message(user, cx);
        let remove = self.session.read(cx).details_can_remove(user);
        let mut first = Some(self.menu_focus.clone());
        let mut focus = |el: gpui::Stateful<gpui::Div>| match first.take() {
            Some(f) => el.track_focus(&f),
            None => el.tab_stop(true).focusable(),
        };
        let list = div()
            .id("details-member-menu")
            .debug_selector(|| "details-member-menu".to_string())
            .role(gpui::Role::Menu)
            .flex()
            .flex_col()
            .w(themes::metrics::LAYOUT_POPOVER_SM)
            .mt(themes::metrics::SPACE_2)
            .p(themes::metrics::SPACE_2)
            .rounded(themes::metrics::radius_md())
            .border(themes::metrics::border_width_hairline())
            .border_color(colors.border)
            .bg(colors.elevated_surface_background)
            .shadow(crate::controls::shadow(crate::controls::Shadow::Md))
            .on_mouse_down_out(cx.listener(|this, _, _, cx| {
                // Kept until the click that follows this press: the panel
                // clears it at the start of every press (`render`).
                if let Some(user) = this.member_menu.take() {
                    this.member_menu_just_closed.closed(user);
                    cx.notify();
                }
            }))
            .on_key_down(cx.listener(|this, e: &KeyDownEvent, _, cx| {
                if e.keystroke.key == "escape" {
                    this.close_member_menu(cx);
                    cx.stop_propagation();
                }
            }))
            .when(message, |d| {
                d.child(crate::controls::on_activate(
                    focus(row(
                        "details-member-message",
                        IconName::Message,
                        t!(l, "details-member-message").into_owned(),
                        colors.text,
                        colors.text_muted,
                    )),
                    cx,
                    |this, _, cx| this.pick_member_action(MemberAction::Message, cx),
                ))
            })
            .child(crate::controls::on_activate(
                focus(row(
                    "details-member-profile",
                    IconName::User,
                    t!(l, "details-member-profile").into_owned(),
                    colors.text,
                    colors.text_muted,
                )),
                cx,
                |this, _, cx| this.pick_member_action(MemberAction::Profile, cx),
            ))
            .when(remove, |d| {
                d.child(crate::controls::on_activate(
                    focus(row(
                        "details-member-remove",
                        IconName::X,
                        t!(l, "details-member-remove").into_owned(),
                        danger,
                        danger,
                    )),
                    cx,
                    |this, _, cx| this.pick_member_action(MemberAction::Remove, cx),
                ))
            });
        gpui::deferred(div().absolute().right_0().top_full().child(list)).priority(1)
    }

    fn members_body(
        &mut self,
        focused: bool,
        theme: &themes::Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let colors = *theme.colors();
        let tokens = parla_tokens(theme);
        let l = i18n::gpui::localizer(cx);
        let placeholder = t!(&l, "details-members-search").into_owned();
        self.input.update(cx, |i, _| i.set_placeholder(placeholder));
        let list = self.shown(cx);
        let shown = &list.rows;
        let hidden = shown.len().saturating_sub(MEMBER_ROWS_MAX);
        let mut body = div()
            .flex()
            .flex_col()
            .gap(themes::metrics::SPACE_4)
            .p(themes::metrics::SPACE_7)
            // The search, with the primary invite beside it (board Members:
            // `.btn-primary` "+ Invite" next to the field).
            .child({
                let search = field_frame(focused, &colors, tokens.border_control)
                    .id("details-members-search")
                    .debug_selector(|| "details-members-search".into())
                    .flex_1()
                    .min_w_0()
                    .gap(themes::metrics::SPACE_4)
                    .child(
                        Icon::new(IconName::Search)
                            .size(themes::metrics::ICON_SIZE_MD)
                            .color(tokens.text_subtle),
                    )
                    .child(div().flex_1().min_w_0().child(self.input.clone()));
                let invite = self.session.read(cx).details_can_admin().then(|| {
                    crate::controls::on_activate(
                        crate::controls::small_button_with_icon(
                            "details-add-people",
                            IconName::Plus,
                            t!(&l, "details-add-people").into_owned(),
                            crate::controls::ButtonKind::Primary,
                            &colors,
                        )
                        .flex_none()
                        .debug_selector(|| "details-add-people".into()),
                        cx,
                        |_, _, cx| cx.emit(ChannelDetailsEvent::Invite),
                    )
                });
                div()
                    .flex()
                    .items_center()
                    .gap(themes::metrics::SPACE_4)
                    .child(search)
                    .children(invite)
            });
        // Board "Show all 42 members": only part of the list is held (the
        // recent authors, or fewer than the count) and the provider can list
        // the rest. The link then replaces the "not available" note.
        let count = self.conversation(cx).and_then(|(_, c)| c.member_count);
        let partial = list.recent || count.is_some_and(|n| n as usize > list.total);
        let show_all =
            partial && !self.members_asked && self.session.read(cx).details_can_list_members();
        if list.recent && list.total > 0 && !show_all {
            body = body.child(
                div()
                    .debug_selector(|| "details-members-recent".into())
                    .text_size(themes::metrics::font_size_xs())
                    .text_color(tokens.text_subtle)
                    .child(t!(&l, "details-members-recent").into_owned()),
            );
        }
        if shown.is_empty() {
            let text = if list.total == 0 {
                t!(&l, "details-members-none").into_owned()
            } else {
                t!(&l, "details-members-no-match").into_owned()
            };
            body = body.child(
                div()
                    .debug_selector(|| "details-members-empty".into())
                    .text_size(themes::metrics::font_size_md())
                    .text_color(colors.text_muted)
                    .child(text),
            );
        }
        // With presence known, the people online come first under their own
        // caps caption, then everyone else (board `.t-caps` "Online · 5").
        let rows: Vec<&MemberRow> = shown.iter().take(MEMBER_ROWS_MAX).collect();
        let options: gpui::SharedString = t!(&l, "details-member-options").into_owned().into();
        let mut col = div().flex().flex_col();
        if rows.iter().any(|r| r.active.is_some()) {
            let online: Vec<&MemberRow> = rows
                .iter()
                .copied()
                .filter(|r| r.active == Some(true))
                .collect();
            let away: Vec<&MemberRow> = rows
                .iter()
                .copied()
                .filter(|r| r.active == Some(false))
                .collect();
            // Presence not known yet: listed last, under no caption.
            let unknown: Vec<&MemberRow> = rows
                .iter()
                .copied()
                .filter(|r| r.active.is_none())
                .collect();
            let caption = |text: String, sel: &'static str| {
                div()
                    .debug_selector(move || sel.into())
                    .pt(themes::metrics::SPACE_4)
                    .pb(themes::metrics::SPACE_2)
                    .px(themes::metrics::SPACE_4)
                    .text_size(themes::metrics::font_size_2xs())
                    .font_weight(themes::metrics::font_weight_semibold())
                    .text_color(tokens.text_subtle)
                    .child(text.to_uppercase())
            };
            if !online.is_empty() {
                let n = online.len();
                col = col.child(caption(
                    t!(&l, "details-members-online", count = n).into_owned(),
                    "details-members-online",
                ));
                for r in online {
                    col = col.child(self.member_row(r, theme, &l, &options, cx));
                }
            }
            if !away.is_empty() {
                let n = away.len();
                col = col.child(caption(
                    t!(&l, "details-members-away", count = n).into_owned(),
                    "details-members-away",
                ));
                for r in away {
                    col = col.child(self.member_row(r, theme, &l, &options, cx));
                }
            }
            for r in unknown {
                col = col.child(self.member_row(r, theme, &l, &options, cx));
            }
        } else {
            for r in rows {
                col = col.child(self.member_row(r, theme, &l, &options, cx));
            }
        }
        body = body.child(col);
        if show_all {
            let label = match count {
                Some(n) => t!(&l, "details-members-show-all-count", count = n),
                None => t!(&l, "details-members-show-all"),
            }
            .into_owned();
            body = body.child(
                div().flex().child(crate::controls::on_activate(
                    div()
                        .id("details-members-show-all")
                        .debug_selector(|| "details-members-show-all".into())
                        .cursor_pointer()
                        .px(themes::metrics::SPACE_4)
                        .rounded(themes::metrics::radius_xs())
                        .tab_stop(true)
                        .focusable()
                        .focus_visible(crate::controls::focus_style(&colors))
                        .hover(|d| d.underline())
                        .text_size(themes::metrics::font_size_sm())
                        .text_color(colors.text_accent)
                        .child(label),
                    cx,
                    |this, _, cx| {
                        this.members_asked = true;
                        this.session.update(cx, |s, cx| s.details_load_members(cx));
                        cx.notify();
                    },
                )),
            );
        }
        if hidden > 0 {
            body = body.child(
                div()
                    .debug_selector(|| "details-members-more".into())
                    .text_size(themes::metrics::font_size_xs())
                    .text_color(tokens.text_subtle)
                    .child(t!(&l, "details-members-more", count = hidden).into_owned()),
            );
        }
        body.into_any_element()
    }

    fn settings_body(&mut self, theme: &themes::Theme, cx: &mut Context<Self>) -> AnyElement {
        let colors = *theme.colors();
        let tokens = parla_tokens(theme);
        let l = i18n::gpui::localizer(cx);
        let prefs = self
            .session
            .read(cx)
            .details_conversation()
            .map(|c| self.session.read(cx).conversation_prefs(c))
            .unwrap_or_default();
        let mut levels = card(theme);
        for (i, level) in crate::conversation_menu::LEVELS.into_iter().enumerate() {
            let last = i + 1 == crate::conversation_menu::LEVELS.len();
            levels = levels.child(check_row(
                format!("details-level-{}", level_key(level)),
                crate::conversation_menu::level_label(level, &l),
                prefs.level == level,
                last,
                &colors,
                tokens.border_subtle,
                cx,
                move |this, _, cx| {
                    this.set_prefs(|p| crate::conversation_menu::with_level(p, level), cx)
                },
            ));
        }
        let mute = card(theme).child(check_row(
            "details-mute".to_string(),
            if prefs.muted {
                t!(&l, "notify-unmute")
            } else {
                t!(&l, "notify-mute")
            }
            .into_owned(),
            prefs.muted,
            true,
            &colors,
            tokens.border_subtle,
            cx,
            |this, _, cx| this.set_prefs(crate::conversation_menu::toggled_mute, cx),
        ));
        let can_archive = self.session.read(cx).details_can_admin();
        // Board ChannelDetails: the channel's name with Rename, for admins.
        let name_card = can_archive
            .then(|| {
                let s = self.session.read(cx);
                let name = s
                    .details_conversation()
                    .and_then(|c| s.details_state().conversations.get(c))
                    .map(|c| format!("#{}", c.name))?;
                Some(
                    card(theme).child(
                        div()
                            .flex()
                            .items_center()
                            .gap(themes::metrics::SPACE_5)
                            .px(themes::metrics::SPACE_6)
                            .py(themes::metrics::SPACE_5)
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .flex_1()
                                    .min_w_0()
                                    .gap(themes::metrics::SPACE_1)
                                    .child(
                                        div()
                                            .text_size(themes::metrics::font_size_xs())
                                            .text_color(tokens.text_subtle)
                                            .child(t!(&l, "details-channel-name").into_owned()),
                                    )
                                    .child(
                                        div()
                                            .truncate()
                                            .font_weight(themes::metrics::font_weight_semibold())
                                            .child(name),
                                    ),
                            )
                            .child(crate::controls::on_activate(
                                crate::controls::button_small(
                                    "details-rename",
                                    t!(&l, "details-rename").into_owned(),
                                    crate::controls::ButtonKind::Secondary,
                                    &colors,
                                )
                                .debug_selector(|| "details-rename".into()),
                                cx,
                                |_, _, cx| cx.emit(ChannelDetailsEvent::Edit),
                            )),
                    ),
                )
            })
            .flatten();
        let mut body = div()
            .flex()
            .flex_col()
            .gap(themes::metrics::SPACE_6)
            .p(themes::metrics::SPACE_7)
            .children(name_card)
            .child(
                div()
                    .text_size(themes::metrics::font_size_xs())
                    .text_color(tokens.text_subtle)
                    .child(t!(&l, "notify-level-title").into_owned()),
            )
            .child(levels)
            .child(mute);
        if can_archive {
            body = body.child(div().flex().child(crate::controls::on_activate(
                danger_row_button(
                    "details-archive",
                    IconName::Archive,
                    t!(&l, "details-archive").into_owned(),
                    theme,
                ),
                cx,
                |_, _, cx| cx.emit(ChannelDetailsEvent::Archive),
            )));
        }
        body.into_any_element()
    }
}

/// A settings row with a check mark when `on`: a tab stop that Enter, Space and
/// a click activate.
#[allow(clippy::too_many_arguments)]
fn check_row<S: ChannelDetailsSource + 'static>(
    id: String,
    label: String,
    on: bool,
    last: bool,
    colors: &themes::ThemeColors,
    separator: gpui::Hsla,
    cx: &mut Context<ChannelDetailsPanel<S>>,
    f: impl Fn(&mut ChannelDetailsPanel<S>, &mut Window, &mut Context<ChannelDetailsPanel<S>>) + 'static,
) -> gpui::Stateful<gpui::Div> {
    let hover = colors.element_hover;
    let accent = colors.text_accent;
    let selector = id.clone();
    crate::controls::on_activate(
        div()
            .id(gpui::SharedString::from(id))
            .debug_selector(move || selector.clone())
            .flex()
            .items_center()
            .gap(themes::metrics::SPACE_5)
            .h(themes::metrics::LAYOUT_SETTING_ROW)
            .px(themes::metrics::SPACE_6)
            .cursor_pointer()
            .tab_stop(true)
            .focusable()
            .focus_visible(crate::controls::focus_style(colors))
            .hover(move |d| d.bg(hover))
            .when(!last, |d| {
                d.border_b(themes::metrics::border_width_hairline())
                    .border_color(separator)
            })
            .text_size(themes::metrics::font_size_md())
            .child(div().flex_1().child(label))
            .child(div().size(themes::metrics::ICON_SIZE_MD).when(on, |d| {
                d.child(
                    Icon::new(IconName::Check)
                        .size(themes::metrics::ICON_SIZE_MD)
                        .color(accent),
                )
            })),
        cx,
        f,
    )
}

fn level_key(level: NotifyLevel) -> &'static str {
    match level {
        NotifyLevel::Default => "default",
        NotifyLevel::All => "all",
        NotifyLevel::Mentions => "mentions",
        NotifyLevel::Nothing => "nothing",
    }
}

impl<S: ChannelDetailsSource + 'static> Render for ChannelDetailsPanel<S> {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let colors = *theme.colors();
        let tokens = parla_tokens(&theme);
        let l = i18n::gpui::localizer(cx);
        let about = self.about(cx);
        let focused = self.input.read(cx).focus_handle(cx).is_focused(window);
        let count = about.as_ref().and_then(|a| a.members);
        let (kind_icon, name) = match &about {
            Some(a) => (
                match a.kind {
                    ConversationKind::Channel => Some(IconName::Hash),
                    ConversationKind::PrivateChannel => Some(IconName::Lock),
                    _ => None,
                },
                a.name.clone(),
            ),
            None => (None, String::new()),
        };
        let body = match (&about, self.tab) {
            (None, _) => div()
                .p(themes::metrics::SPACE_7)
                .text_size(themes::metrics::font_size_md())
                .text_color(colors.text_muted)
                .child(t!(&l, "details-none").into_owned())
                .into_any_element(),
            (Some(a), DetailsTab::About) => self.about_body(a, &theme, &l, cx),
            (Some(_), DetailsTab::Members) => self.members_body(focused, &theme, cx),
            (Some(_), DetailsTab::Settings) => self.settings_body(&theme, cx),
        };
        div()
            .key_context(KEY_CONTEXT)
            .track_focus(&self.focus)
            .on_key_down(cx.listener(Self::on_key_down))
            // Painted before the member menu, so this runs before the menu's
            // press-outside: a stale "just closed" from an earlier press
            // never stops a later click from opening the menu.
            .capture_any_mouse_down(cx.listener(|this, _, _, _| {
                this.member_menu_just_closed.clear();
            }))
            .debug_selector(|| "channel-details".into())
            .flex()
            .flex_col()
            .size_full()
            .bg(colors.surface_background)
            .text_color(colors.text)
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(themes::metrics::SPACE_3)
                    .flex_none()
                    .h(themes::metrics::LAYOUT_HEADER)
                    .pl(themes::metrics::SPACE_7)
                    .pr(themes::metrics::SPACE_5)
                    .border_b(themes::metrics::border_width_hairline())
                    .border_color(tokens.border_subtle)
                    .child(
                        div()
                            .flex()
                            .flex_1()
                            .min_w_0()
                            .items_center()
                            .gap(themes::metrics::SPACE_2)
                            .when_some(kind_icon, |d, i| {
                                d.child(
                                    Icon::new(i)
                                        .size(themes::metrics::ICON_SIZE_MD)
                                        .color(colors.text),
                                )
                            })
                            .child(
                                div()
                                    .overflow_hidden()
                                    .whitespace_nowrap()
                                    .text_ellipsis()
                                    .text_size(themes::metrics::font_size_lg())
                                    .font_weight(themes::metrics::font_weight_bold())
                                    .child(if name.is_empty() {
                                        t!(&l, "details-title").into_owned()
                                    } else {
                                        name
                                    }),
                            ),
                    )
                    .when(about.is_some(), |d| {
                        d.child(
                            icon_button(
                                "details-pop-out",
                                IconName::External,
                                t!(&l, "details-pop-out").into_owned(),
                                &colors,
                                {
                                    let this = cx.entity();
                                    move |_, cx| {
                                        this.update(cx, |_, cx| {
                                            cx.emit(ChannelDetailsEvent::PopOut)
                                        })
                                    }
                                },
                            )
                            .debug_selector(|| "details-pop-out".into()),
                        )
                    })
                    .child(
                        icon_button(
                            "details-close",
                            IconName::X,
                            t!(&l, "details-close").into_owned(),
                            &colors,
                            {
                                let this = cx.entity();
                                move |_, cx| this.update(cx, |this, cx| this.close(cx))
                            },
                        )
                        .debug_selector(|| "details-close".into()),
                    ),
            )
            .children(
                about
                    .as_ref()
                    .map(|a| self.quick_actions(a, &theme, &l, cx)),
            )
            .child(
                div()
                    .flex()
                    .flex_none()
                    .mt(themes::metrics::SPACE_4)
                    .px(themes::metrics::SPACE_7)
                    .border_b(themes::metrics::border_width_hairline())
                    .border_color(tokens.border_subtle)
                    .child(tab_button(
                        "details-tab-about",
                        t!(&l, "details-tab-about").into_owned(),
                        None,
                        self.tab == DetailsTab::About,
                        DetailsTab::About,
                        &theme,
                        cx,
                    ))
                    .child(tab_button(
                        "details-tab-members",
                        t!(&l, "details-tab-members").into_owned(),
                        count,
                        self.tab == DetailsTab::Members,
                        DetailsTab::Members,
                        &theme,
                        cx,
                    ))
                    .child(tab_button(
                        "details-tab-settings",
                        t!(&l, "details-tab-settings").into_owned(),
                        None,
                        self.tab == DetailsTab::Settings,
                        DetailsTab::Settings,
                        &theme,
                        cx,
                    )),
            )
            .child(
                div()
                    .id("details-body")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .child(body),
            )
    }
}

/// One tab of the strip: underlined in the signal colour while selected.
fn tab_button<S: ChannelDetailsSource + 'static>(
    id: &'static str,
    label: String,
    chip: Option<u32>,
    on: bool,
    to: DetailsTab,
    theme: &themes::Theme,
    cx: &mut Context<ChannelDetailsPanel<S>>,
) -> gpui::Stateful<gpui::Div> {
    let colors = *theme.colors();
    crate::controls::on_activate(
        div()
            .id(id)
            .debug_selector(move || id.to_string())
            .flex()
            .items_center()
            .gap(themes::metrics::SPACE_3)
            .h(themes::metrics::ruled_rows(
                themes::metrics::LAYOUT_DETAILS_TAB_HEIGHT,
                &[themes::metrics::font_size_md()],
                themes::metrics::border_width_strong(),
            ))
            .px(themes::metrics::SPACE_1)
            .mr(themes::metrics::SPACE_6)
            .border_b(themes::metrics::border_width_strong())
            .border_color(if on {
                parla_tokens(theme).signal
            } else {
                gpui::transparent_black()
            })
            .text_size(themes::metrics::font_size_md())
            .font_weight(if on {
                themes::metrics::font_weight_semibold()
            } else {
                themes::metrics::font_weight_medium()
            })
            .text_color(if on { colors.text } else { colors.text_muted })
            .cursor_pointer()
            .tab_stop(true)
            .focusable()
            .focus_visible(crate::controls::focus_style(&colors))
            .child(label)
            .when_some(chip, |d, n| {
                d.child(
                    div()
                        .px(themes::metrics::SPACE_2)
                        .rounded(themes::metrics::radius_full())
                        .bg(colors.element_hover)
                        .text_size(themes::metrics::font_size_xs())
                        .text_color(colors.text_muted)
                        .child(n.to_string()),
                )
            }),
        cx,
        move |this, _, cx| this.set_tab(to, cx),
    )
}
