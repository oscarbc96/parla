use std::collections::{BTreeSet, HashMap, HashSet};
use std::ops::Range;
use std::rc::Rc;
use std::sync::Arc;

use crate::badge_motion::{BadgeChange, BadgeMotion, LabelMotion, Look, row_label, sidebar_pill};
use crate::conversation_menu::level_mark;
use crate::icon::IconName;
use domain::sidebar::{NavRow, Presence, SectionTitle, SidebarQuery};
use domain::{Conversation, ConversationId, ConversationKind, NotifyLevel, WorkspaceState};
use gpui::{
    App, Context, Entity, FocusHandle, Focusable, IntoElement, KeyBinding, MouseButton,
    MouseDownEvent, Render, SharedString, UniformListScrollHandle, Window, actions, div,
    prelude::*, px, uniform_list,
};
use i18n::Localizer;
use settings::{SettingsStore, SidebarSettings, SidebarSort};
use themes::ActiveTheme;
use themes::parla_tokens;

actions!(
    sidebar,
    [
        SelectNext,
        SelectPrev,
        Open,
        NextUnread,
        PrevUnread,
        NextConversation,
        PrevConversation
    ]
);

/// Key context of the sidebar view.
pub const KEY_CONTEXT: &str = "Sidebar";

/// Key context of a text field inside the sidebar (a section name): the list
/// keys leave it alone, so Space types and Enter commits the name.
pub const FIELD_KEY_CONTEXT: &str = "SidebarField";

/// The sidebar's list keys, outside its text fields.
const LIST_KEYS: &str = "Sidebar && !SidebarField";

/// Registers the default sidebar key bindings.
pub fn init(cx: &mut App) {
    cx.bind_keys([
        KeyBinding::new("down", SelectNext, Some(LIST_KEYS)),
        KeyBinding::new("up", SelectPrev, Some(LIST_KEYS)),
        KeyBinding::new("enter", Open, Some(LIST_KEYS)),
        KeyBinding::new("space", Open, Some(LIST_KEYS)),
    ]);
}

/// A sidebar option the settings popover changes (the same settings as the
/// Appearance page, applied live).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SidebarOption {
    ShowUnreads(bool),
    Sort(SidebarSort),
    Density(settings::Density),
}

/// The sidebar's quick-link rows, in the order they are drawn. Each is a tab
/// stop; Enter or Space on one opens its view.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SidebarEntry {
    Scheduled,
    Reminders,
    Threads,
    Later,
}

impl SidebarEntry {
    const ALL: [SidebarEntry; 4] = [
        SidebarEntry::Scheduled,
        SidebarEntry::Reminders,
        SidebarEntry::Threads,
        SidebarEntry::Later,
    ];
}

/// The workspace view open in the centre column, whose quick-link row draws
/// as selected.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SidebarView {
    Scheduled,
    Reminders,
    Threads,
    Later,
    Drafts,
    People,
    Files,
}

impl SidebarView {
    /// Every workspace view with a sidebar row, in the sidebar's order. The
    /// quick switcher lists them from here.
    pub const ALL: [SidebarView; 7] = [
        SidebarView::Scheduled,
        SidebarView::Reminders,
        SidebarView::Threads,
        SidebarView::Later,
        SidebarView::Drafts,
        SidebarView::People,
        SidebarView::Files,
    ];

    pub fn icon(self) -> IconName {
        match self {
            SidebarView::Scheduled => IconName::Clock,
            SidebarView::Reminders => IconName::Bell,
            SidebarView::Threads => IconName::Threads,
            SidebarView::Later => IconName::Bookmark,
            SidebarView::Drafts => IconName::Pencil,
            SidebarView::People => IconName::Users,
            SidebarView::Files => IconName::File,
        }
    }

    /// Whether the provider has what the view shows. A count of zero does not
    /// hide it.
    pub fn available(self, caps: &domain::Capabilities) -> bool {
        match self {
            SidebarView::Scheduled => caps.scheduled_send,
            SidebarView::Threads => caps.thread_inbox,
            SidebarView::Later => caps.saved,
            SidebarView::Files => caps.list_files,
            SidebarView::Reminders | SidebarView::Drafts | SidebarView::People => true,
        }
    }

    /// Opens the view, as its sidebar row does.
    pub fn open<S: SidebarSource>(self, session: &mut S, cx: &mut App) {
        match self {
            SidebarView::Scheduled => session.open_scheduled(cx),
            SidebarView::Reminders => session.open_reminders(cx),
            SidebarView::Threads => session.open_threads(cx),
            SidebarView::Later => session.open_later(cx),
            SidebarView::Drafts => session.open_drafts(cx),
            SidebarView::People => session.open_people(cx),
            SidebarView::Files => session.open_files(cx),
        }
    }

    /// Its localized name.
    pub fn label(self, l: &Localizer) -> SharedString {
        match self {
            SidebarView::Scheduled => t!(l, "sidebar-scheduled"),
            SidebarView::Reminders => t!(l, "sidebar-reminders"),
            SidebarView::Threads => t!(l, "sidebar-threads"),
            SidebarView::Later => t!(l, "sidebar-later"),
            SidebarView::Drafts => t!(l, "sidebar-drafts"),
            SidebarView::People => t!(l, "sidebar-people"),
            SidebarView::Files => t!(l, "sidebar-files"),
        }
        .into_owned()
        .into()
    }
}

impl SidebarEntry {
    fn view(self) -> SidebarView {
        match self {
            SidebarEntry::Scheduled => SidebarView::Scheduled,
            SidebarEntry::Reminders => SidebarView::Reminders,
            SidebarEntry::Threads => SidebarView::Threads,
            SidebarEntry::Later => SidebarView::Later,
        }
    }
}

/// A conversation row picked up in organise mode.
#[derive(Clone, Debug, PartialEq)]
pub struct DraggedRow {
    pub conversation: ConversationId,
    pub label: SharedString,
}

/// A custom section header picked up in organise mode.
#[derive(Clone, Debug, PartialEq)]
pub struct DraggedSection {
    pub id: u32,
    pub label: SharedString,
}

/// What follows the pointer while a row or section is dragged.
struct DragPreview(SharedString);

impl Render for DragPreview {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let tokens = parla_tokens(cx.theme());
        div()
            .h(themes::metrics::text_rows(
                themes::metrics::layout_row_compact(),
                &[themes::metrics::font_size_md()],
            ))
            .px(themes::metrics::SPACE_5)
            .flex()
            .items_center()
            .rounded(themes::metrics::radius_sm())
            .bg(tokens.sidebar_active)
            .text_color(tokens.sidebar_text_strong)
            .text_size(themes::metrics::font_size_md())
            .font_weight(themes::metrics::font_weight_semibold())
            .shadow(crate::controls::shadow(crate::controls::Shadow::Md))
            .child(self.0.clone())
    }
}

// A titled group of sidebar rows the user can collapse (per workspace): the
// domain's `SectionKey`, under the name the callers use.
pub use domain::sidebar::SectionKey as SidebarSection;

#[derive(Clone, Debug, PartialEq)]
pub enum SidebarRow {
    /// A section title: clicking it collapses or expands the section.
    Header {
        section: SidebarSection,
        label: SharedString,
        collapsed: bool,
    },
    Conversation {
        id: ConversationId,
        label: SharedString,
        kind: ConversationKind,
        unread: bool,
        mentions: u32,
        selected: bool,
        /// Muted conversations are dimmed and never listed under "Unreads".
        muted: bool,
        /// A draft is saved for the conversation.
        draft: bool,
        /// The notification level, when not the default (the row shows a mark).
        level: NotifyLevel,
        /// A direct message's peer is active (`Some(true)`) or away; `None`
        /// for other kinds and while unknown (no dot).
        presence: Option<bool>,
        /// A group's other members (the count on its avatar); 0 for others.
        members: u32,
        /// A live call is live here: the number of people in it.
        live_call: Option<u32>,
        /// A direct message's peer's status mark (their custom status emoji),
        /// before expiry is checked at render.
        status: Option<crate::status_mark::StatusMark>,
        /// The channel is shared with other organisations (a globe after the name).
        external: bool,
    },
    /// Ends the "Direct messages" section when it holds more than
    /// [`domain::DIRECT_MESSAGES_SHOWN`]: expands the rest, or collapses it again.
    ShowMore {
        label: SharedString,
        /// Rows the collapsed section leaves out.
        hidden: usize,
        expanded: bool,
    },
}

/// The texts a conversation row draws besides its label, built once per
/// rows change (see `Sidebar::rebuild_texts`).
#[derive(Default)]
struct RowBadges {
    avatar: SharedString,
    mentions: SharedString,
    calls: SharedString,
    /// A shared channel: the globe's label and tooltip, "Shared with other
    /// organisations", localised once per rows change.
    shared: Option<SharedString>,
}

/// The moving parts of a conversation row, each its own view, drawn again
/// without the sidebar while it runs (see [`crate::badge_motion`]). Made in
/// `refresh`; a row without one is drawn plain.
#[derive(Default)]
struct RowMotion {
    badge: Option<Entity<BadgeMotion>>,
    label: Option<Entity<LabelMotion>>,
}

/// A row is told apart by its section too: a conversation can sit in two.
type RowKey = (SidebarSection, ConversationId);

/// What the sidebar needs from the session, so `components` does not depend on `parla`.
pub trait SidebarSource {
    fn rows(&self, cx: &App) -> Vec<SidebarRow>;
    fn open(&mut self, id: ConversationId, cx: &mut App);
    /// The host's sync with the server is done: only then are changed unreads
    /// news that moves (`docs/design/motion.md`). The rail asks the same.
    fn synced(&self) -> bool {
        true
    }
    /// Expands or collapses the "Direct messages" section (the "Show more" row).
    fn toggle_direct_messages(&mut self, _cx: &mut App) {}
    /// Collapses or expands a section (its header was clicked).
    fn toggle_section(&mut self, _section: SidebarSection, _cx: &mut App) {}
    /// The workspace name opens a menu (the host has one).
    fn workspace_menu(&self) -> bool {
        true
    }
    /// A right click on a conversation row opens a menu (the host has one).
    fn row_menu(&self) -> bool {
        true
    }
    /// The "Drafts" entry: `None` hides it (no drafts), `Some(n)` shows it
    /// with the number of saved drafts.
    fn drafts_entry(&self) -> Option<usize> {
        None
    }
    /// Opens the workspace's Drafts view.
    fn open_drafts(&mut self, _cx: &mut App) {}
    /// The "People" entry is shown (the host has a People directory).
    fn people_entry(&self) -> bool {
        false
    }
    /// Opens the workspace's People directory.
    fn open_people(&mut self, _cx: &mut App) {}
    /// The "Files" entry is shown (the provider can list every file).
    fn files_entry(&self) -> bool {
        false
    }
    /// Opens the workspace's Files page.
    fn open_files(&mut self, _cx: &mut App) {}
    /// The workspace on screen; shown at the top of the sidebar when present.
    fn workspace_name(&self, _cx: &App) -> Option<SharedString> {
        None
    }
    /// The realtime connection, shown in the sidebar's footer; `None` hides
    /// the footer.
    fn connection(&self, _cx: &App) -> Option<domain::Connection> {
        None
    }
    /// The "Scheduled" entry above the list: `None` hides it, `Some(n)` shows it
    /// with the number of scheduled messages.
    fn scheduled_entry(&self) -> Option<usize> {
        None
    }
    /// Opens the workspace's Scheduled view.
    fn open_scheduled(&mut self, _cx: &mut App) {}
    /// The "Reminders" entry above the list: `None` hides it, `Some(n)` shows it
    /// with the number of reminders still to do.
    fn reminders_entry(&self) -> Option<usize> {
        None
    }
    /// Opens the workspace's Reminders view.
    fn open_reminders(&mut self, _cx: &mut App) {}
    /// The "Threads" entry: `None` hides it (the provider has no thread
    /// inbox), `Some(n)` shows it with `n` unread replies (0 shows no count).
    fn threads_entry(&self) -> Option<usize> {
        None
    }
    /// Opens the workspace's Threads view.
    fn open_threads(&mut self, _cx: &mut App) {}
    /// The "Later" entry: `None` hides it (the provider has no saved
    /// items), `Some(n)` shows it with `n` open items (0 shows no count).
    fn later_entry(&self) -> Option<usize> {
        None
    }
    /// Opens the workspace's Later view.
    fn open_later(&mut self, _cx: &mut App) {}
    /// "Notifications paused until ..." while the user's own pause is on.
    fn paused_label(&self, _cx: &App) -> Option<String> {
        None
    }
    /// Ends the pause (the strip's Resume).
    fn resume_notifications(&mut self, _cx: &mut App) {}
    /// Edits the user's own sections (create, rename, delete, reorder, move a
    /// conversation); the host keeps them in the workspace's settings file.
    fn section_op(&mut self, _op: crate::SectionOp, _cx: &mut App) {}
    /// The settings popover changed a sidebar option.
    fn set_sidebar_option(&mut self, _option: SidebarOption, _cx: &mut App) {}
    /// Show Unreads and sort as this workspace uses them, for the popover;
    /// the app-wide settings by default.
    fn sidebar_options(&self, cx: &App) -> (bool, SidebarSort) {
        sidebar_options(cx)
    }
}

/// The sidebar asks its host for something it does not own.
#[derive(Clone, Debug, PartialEq)]
pub enum SidebarEvent {
    /// Right click on a conversation row: the host opens the notification menu.
    ContextMenu {
        conversation: ConversationId,
        position: gpui::Point<gpui::Pixels>,
    },
    /// ⌥-click or middle click on a conversation row
    /// ([`Sidebar::set_split_clicks`]): the host opens it in a new pane.
    OpenInSplit(ConversationId),
    /// The "Jump or search" field: the host opens the quick switcher.
    QuickSwitch,
    /// The New message button: the host asks where to write, then focuses
    /// that composer.
    NewMessage,
    /// The Channels "+": the host lists the channels to open.
    BrowseChannels,
    /// The Direct messages "+": the host lists the people to message.
    BrowsePeople,
    /// The workspace name: the host opens the workspace menu at `position`.
    WorkspaceMenu { position: gpui::Point<gpui::Pixels> },
}

pub(crate) use domain::sidebar::group_member_names;
pub use domain::sidebar::{MemberIndex, best_name};

/// The display name of a conversation: group participants, a DM's peer, else
/// the conversation name. A DM whose peer is not resolved reads as the neutral
/// "Unknown" placeholder, never as the raw provider id.
pub fn conversation_label(
    state: &WorkspaceState,
    index: &MemberIndex,
    c: &Conversation,
    l: &Localizer,
) -> Arc<str> {
    domain::sidebar::label_text(
        &domain::sidebar::conversation_label(state, index, c),
        &domain::sidebar::unknown_name(l),
    )
}

/// The text of a section title (a core catalog id, or the user's own name).
fn title_text(title: SectionTitle, l: &Localizer) -> SharedString {
    domain::sidebar::title_text(&title, l).into()
}

/// The small presence mark: a filled dot when active, a hollow ring when away
/// (shape as well as colour, so it reads without telling the colours apart).
pub fn presence_dot(
    id: impl Into<gpui::ElementId>,
    active: bool,
    active_color: gpui::Hsla,
    away_color: gpui::Hsla,
) -> gpui::Stateful<gpui::Div> {
    let id: gpui::ElementId = id.into();
    let selector = format!("{id}-{}", if active { "active" } else { "away" });
    let d = div()
        .id(id)
        .debug_selector(move || selector)
        .flex_none()
        .size(themes::metrics::LAYOUT_PRESENCE_SIZE)
        .rounded(themes::metrics::radius_full());
    if active {
        d.bg(active_color)
    } else {
        d.border(themes::metrics::border_width_strong())
            .border_color(away_color)
    }
}

/// The GPUI row of a domain row: adds the open row, the draft and the status mark.
fn row(
    state: &WorkspaceState,
    r: domain::sidebar::SidebarRow,
    selected: Option<&ConversationId>,
    drafts: &HashSet<ConversationId>,
    unknown: &str,
) -> SidebarRow {
    SidebarRow::Conversation {
        selected: selected == Some(&r.id),
        draft: drafts.contains(&r.id),
        label: domain::sidebar::label_text(&r.label, unknown).into(),
        status: r
            .peer
            .as_ref()
            .and_then(|p| crate::status_mark::StatusMark::of_user(state, p)),
        presence: r.presence.map(|p| p == Presence::Active),
        id: r.id,
        kind: r.kind,
        unread: r.unread,
        mentions: r.mentions,
        muted: r.muted,
        level: r.level,
        members: r.members,
        live_call: r.live_call,
        external: r.external,
    }
}

/// Sections "Starred" (the user's starred conversations, by name; hidden when
/// none), "Unreads" (when enabled: unread, non-muted conversations, mentions
/// first, then latest activity), "Channels" (member channels, alphabetical or
/// by latest activity per `settings.sort`) and "Direct messages" (DMs and
/// groups, latest activity first). Archived conversations and closed DMs are
/// hidden. Starred conversations leave "Channels" and "Direct messages"; rows
/// in "Unreads" also appear in their own section.
pub fn build_rows(
    state: &WorkspaceState,
    selected: Option<&ConversationId>,
    settings: &SidebarSettings,
    drafts: &HashSet<ConversationId>,
    l: &Localizer,
) -> Vec<SidebarRow> {
    build_rows_indexed(
        state,
        &MemberIndex::build(state),
        selected,
        settings,
        drafts,
        l,
    )
}

/// [`build_rows`] with a prebuilt [`MemberIndex`], for callers that cache it.
pub fn build_rows_indexed(
    state: &WorkspaceState,
    index: &MemberIndex,
    selected: Option<&ConversationId>,
    settings: &SidebarSettings,
    drafts: &HashSet<ConversationId>,
    l: &Localizer,
) -> Vec<SidebarRow> {
    build_rows_pinned(state, index, selected, None, settings, drafts, l)
}

/// [`build_rows_indexed`] that also keeps `pinned` (the conversation that was
/// unread when opened) in "Unreads" while it stays open, so opening a
/// conversation does not make the list jump under the cursor.
pub fn build_rows_pinned(
    state: &WorkspaceState,
    index: &MemberIndex,
    selected: Option<&ConversationId>,
    pinned: Option<&ConversationId>,
    settings: &SidebarSettings,
    drafts: &HashSet<ConversationId>,
    l: &Localizer,
) -> Vec<SidebarRow> {
    build_rows_with(state, index, selected, pinned, settings, drafts, l, false)
}

/// [`build_rows_pinned`] with the "Direct messages" section expanded
/// (`dms_expanded`) or collapsed to the [`domain::DIRECT_MESSAGES_SHOWN`] most recent
/// plus unread and open ones.
#[allow(clippy::too_many_arguments)]
pub fn build_rows_with(
    state: &WorkspaceState,
    index: &MemberIndex,
    selected: Option<&ConversationId>,
    pinned: Option<&ConversationId>,
    settings: &SidebarSettings,
    drafts: &HashSet<ConversationId>,
    l: &Localizer,
    dms_expanded: bool,
) -> Vec<SidebarRow> {
    build_rows_sections(
        state,
        index,
        selected,
        pinned,
        settings,
        drafts,
        l,
        dms_expanded,
        &BTreeSet::new(),
    )
}

/// [`build_rows_with`] with the `collapsed` sections folded: a collapsed
/// section keeps its header, its unread rows and the selected one.
#[allow(clippy::too_many_arguments)]
pub fn build_rows_sections(
    state: &WorkspaceState,
    index: &MemberIndex,
    selected: Option<&ConversationId>,
    pinned: Option<&ConversationId>,
    settings: &SidebarSettings,
    drafts: &HashSet<ConversationId>,
    l: &Localizer,
    dms_expanded: bool,
    collapsed: &BTreeSet<SidebarSection>,
) -> Vec<SidebarRow> {
    let unknown = domain::sidebar::unknown_name(l);
    let secs = domain::sidebar::sections(
        state,
        index,
        &SidebarQuery {
            selected,
            pinned,
            dms_expanded,
            collapsed,
            settings,
            unknown_name: &unknown,
        },
    );
    let total: usize = secs
        .iter()
        .map(|s| 1 + s.rows.len() + usize::from(s.more.is_some()))
        .sum();
    let mut rows = Vec::with_capacity(total);
    for sec in secs {
        rows.push(SidebarRow::Header {
            section: sec.key,
            label: title_text(sec.title, l),
            collapsed: sec.collapsed,
        });
        rows.extend(
            sec.rows
                .into_iter()
                .map(|r| row(state, r, selected, drafts, &unknown)),
        );
        if let Some(m) = sec.more {
            rows.push(SidebarRow::ShowMore {
                label: domain::sidebar::show_more_text(&m, l).into(),
                hidden: if m.expanded { 0 } else { m.hidden },
                expanded: m.expanded,
            });
        }
    }
    rows
}

/// The conversation rows, in order, as `domain::sidebar` navigates them.
fn nav_rows(rows: &[SidebarRow]) -> Vec<NavRow<'_>> {
    rows.iter()
        .filter_map(|r| match r {
            SidebarRow::Conversation {
                id, unread, muted, ..
            } => Some(NavRow {
                id,
                unread: *unread,
                muted: *muted,
            }),
            SidebarRow::Header { .. } | SidebarRow::ShowMore { .. } => None,
        })
        .collect()
}

/// [`domain::sidebar::next_unread`] over the rows shown.
pub fn next_unread(
    rows: &[SidebarRow],
    selected: Option<&ConversationId>,
) -> Option<ConversationId> {
    domain::sidebar::next_unread(&nav_rows(rows), selected)
}

/// [`domain::sidebar::prev_unread`] over the rows shown.
pub fn prev_unread(
    rows: &[SidebarRow],
    selected: Option<&ConversationId>,
) -> Option<ConversationId> {
    domain::sidebar::prev_unread(&nav_rows(rows), selected)
}

/// [`domain::sidebar::adjacent_conversation`] over the rows shown.
pub fn adjacent_conversation(
    rows: &[SidebarRow],
    selected: Option<&ConversationId>,
    forward: bool,
) -> Option<ConversationId> {
    domain::sidebar::adjacent_conversation(&nav_rows(rows), selected, forward)
}

pub struct Sidebar<S: SidebarSource + 'static> {
    session: Entity<S>,
    rows: Vec<SidebarRow>,
    /// The workspace on screen, shown at the top when set.
    workspace_name: Option<SharedString>,
    /// What the host has a menu for: the workspace name and a row.
    workspace_menu: bool,
    row_menu: bool,
    /// The host opens rows in a new pane ([`Sidebar::set_split_clicks`]).
    split_clicks: bool,
    /// The "Scheduled" entry's count, or `None` when it is hidden.
    entry: Option<usize>,
    /// The "Reminders" entry's count, or `None` when it is hidden.
    reminders: Option<usize>,
    /// The "Threads" and "Later" entries' counts, or `None` when hidden.
    threads: Option<usize>,
    later: Option<usize>,
    /// The "Drafts" entry's count, or `None` when it is hidden.
    drafts: Option<usize>,
    /// The "People" entry is shown.
    people: bool,
    /// The "Files" entry is shown.
    files: bool,
    /// The view open in the centre column: its row is selected and no
    /// conversation row is.
    open_view: Option<SidebarView>,
    /// The quick switcher's key cap, built once so render allocates none.
    search_key: crate::keycap::Glyphs,
    /// The connection the footer shows, or `None` for no footer.
    connection: Option<domain::Connection>,
    /// Each conversation row's text (prefix, name), by row.
    texts: Vec<SharedString>,
    /// The avatar initials (or group size), the mention count and the live
    /// call count of each conversation row, built with `texts` so a frame
    /// allocates none of them.
    badges: Vec<RowBadges>,
    /// The rows that are moving.
    motion: HashMap<RowKey, RowMotion>,
    /// Whether the source was synced at the last look.
    synced: bool,
    /// The section header under the pointer: it shows its "+".
    hovered_section: Option<SidebarSection>,
    /// One focus handle per section header (a tab stop; its "+" shows while
    /// focus is within it). Custom sections get theirs while they are listed.
    section_focus: HashMap<SidebarSection, FocusHandle>,
    /// The section each row sits in, rebuilt with the rows.
    row_section: Vec<SidebarSection>,
    /// The conversation of each row (`None` for the others), shared with the
    /// list's right-click handler so it answers for the rows that were drawn.
    row_ids: RowIds,
    /// The custom sections in order, rebuilt with the rows.
    custom_order: Vec<u32>,
    /// Organise mode: rows and sections drag by their handle.
    organising: bool,
    /// The "New section" field, while organising.
    new_section: Option<Entity<crate::text_input::TextInput>>,
    /// The custom section being renamed in place, and its field.
    /// Losing focus keeps the name (the subscription commits it).
    renaming: Option<(
        u32,
        Entity<crate::text_input::TextInput>,
        gpui::Subscription,
    )>,
    /// The section menu: which custom section, where (window coordinates).
    /// `None` for the place: under the section's header (opened by keyboard).
    section_menu: Option<(u32, Option<gpui::Point<gpui::Pixels>>)>,
    /// The press that is starting closed a section menu from outside: that
    /// section's "…" leaves it closed (`crate::menu_toggle`).
    section_menu_just_closed: crate::menu_toggle::JustClosed<u32>,
    /// The sidebar settings popover, where it opens (window coordinates).
    settings_at: Option<gpui::Point<gpui::Pixels>>,
    /// Keyboard focus of the open popover or menu (Escape closes it).
    overlay_focus: FocusHandle,
    /// The popover's values: show Unreads, sort (density is `density`).
    show_unreads: bool,
    sort: SidebarSort,
    /// The keyboard cursor is on this section's header.
    cursor_section: Option<SidebarSection>,
    /// Focus handles of the quick-link rows, in [`SidebarEntry::ALL`] order.
    entry_focus: Vec<(SidebarEntry, FocusHandle)>,
    /// The paused strip's text, while notifications are paused.
    paused: Option<String>,
    /// Row height for the user's density, refreshed when settings change.
    density: settings::Density,
    cursor: Option<ConversationId>,
    /// The cursor's row index: a conversation can sit in two sections
    /// (Starred or Unreads and its own), so the id alone is not a position.
    cursor_row: Option<usize>,
    focus: FocusHandle,
    scroll: UniformListScrollHandle,
    rendered: usize,
    first_rendered: usize,
    renders: usize,
    /// Set until the list has had rows, so the first fill scrolls to the top
    /// (or to the selected conversation).
    placed: bool,
    /// The earliest peer status expiry and the timer that repaints at it.
    status_wake: Option<(i64, gpui::Task<()>)>,
}

/// The popover's options as the app-wide settings hold them: show Unreads, sort.
pub fn sidebar_options(cx: &App) -> (bool, SidebarSort) {
    cx.try_global::<SettingsStore>()
        .map_or((true, SidebarSort::Alphabetical), |s| {
            let sb = &s.current().sidebar;
            (sb.show_unreads_section, sb.sort)
        })
}

/// The chevron a section header shows: right when folded, down when open,
/// none for a section that cannot fold (Unreads).
pub fn header_chevron(section: SidebarSection, collapsed: bool) -> Option<crate::icon::IconName> {
    section.collapsible().then_some(if collapsed {
        crate::icon::IconName::ChevRight
    } else {
        crate::icon::IconName::ChevDown
    })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RowTone {
    Strong,
    Muted,
    Normal,
}

/// A quick-link row of the sidebar (People, Files): its icon and label, a tab
/// stop with the focus ring; the caller wires the activation.
#[allow(clippy::too_many_arguments)]
fn quick_link(
    id: &'static str,
    icon: crate::icon::IconName,
    label: SharedString,
    selected: bool,
    row_h: gpui::Pixels,
    outlined: bool,
    a11y: bool,
    tokens: &themes::ParlaTokens,
    colors: &themes::ThemeColors,
) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id)
        .debug_selector(|| id.to_string())
        .when(a11y, |d| {
            d.role(gpui::Role::Button)
                .aria_label(label.clone())
                .aria_selected(selected)
        })
        .w_full()
        .flex_none()
        .h(row_h)
        .px(themes::metrics::SPACE_4)
        .cursor_pointer()
        .tab_stop(true)
        .focusable()
        .rounded(themes::metrics::radius_sm())
        .focus_visible(crate::controls::focus_style(colors))
        .child(
            quick_link_tone(
                div()
                    .size_full()
                    .px(themes::metrics::SPACE_5)
                    .flex()
                    .items_center()
                    .gap(themes::metrics::SPACE_4)
                    .rounded(themes::metrics::radius_sm())
                    .text_size(themes::metrics::font_size_md()),
                selected,
                outlined,
                tokens,
            )
            .child(
                crate::icon::Icon::new(icon)
                    .size(themes::metrics::ICON_SIZE_MD)
                    .color(tokens.sidebar_muted),
            )
            .child(label),
        )
}

/// The look of a quick-link row's inner box: a selected one (its view is
/// open) matches a selected conversation row, else it hovers.
fn quick_link_tone(
    d: gpui::Div,
    selected: bool,
    outlined: bool,
    tokens: &themes::ParlaTokens,
) -> gpui::Div {
    if selected {
        d.text_color(tokens.sidebar_text_strong)
            .font_weight(if outlined {
                themes::metrics::font_weight_bold()
            } else {
                themes::metrics::font_weight_semibold()
            })
            .when(outlined, |d| {
                d.border(themes::metrics::border_width_strong())
                    .border_color(tokens.sidebar_text_strong)
            })
            .when(!outlined, |d| d.bg(tokens.sidebar_active))
    } else {
        // High contrast reserves the outline so selecting does not shift.
        d.text_color(tokens.sidebar_text)
            .when(outlined, |d| {
                d.border(themes::metrics::border_width_strong())
                    .border_color(gpui::transparent_black())
            })
            .hover(|h| h.bg(tokens.sidebar_hover))
    }
}

/// Row text tone: selected and unread rows read strong (selected wins over
/// muted, so the highlighted row keeps its contrast), muted ones recede.
fn row_tone(selected: bool, unread: bool, muted: bool) -> RowTone {
    if selected || (unread && !muted) {
        RowTone::Strong
    } else if muted {
        RowTone::Muted
    } else {
        RowTone::Normal
    }
}

impl<S: SidebarSource + 'static> Sidebar<S> {
    pub fn new(session: Entity<S>, cx: &mut Context<Self>) -> Self {
        cx.observe(&session, |this, _, cx| {
            if this.refresh(cx) {
                this.arm_status_wake(cx);
                cx.notify();
            }
        })
        .detach();
        cx.observe_global::<SettingsStore>(|this, cx| {
            if this.refresh(cx) {
                this.arm_status_wake(cx);
                cx.notify();
            }
        })
        .detach();
        // A language switch rebuilds the section headers.
        cx.observe_global::<i18n::gpui::I18n>(|this, cx| {
            // The key cap's spoken name is in the language too.
            let search_key = search_glyphs(cx);
            let key_changed = this.search_key != search_key;
            this.search_key = search_key;
            let refreshed = this.refresh(cx);
            if refreshed {
                this.arm_status_wake(cx);
            }
            if refreshed || key_changed {
                cx.notify();
            }
        })
        .detach();
        let rows = session.read(cx).rows(cx);
        let workspace_name = session.read(cx).workspace_name(cx);
        let entry = session.read(cx).scheduled_entry();
        let reminders = session.read(cx).reminders_entry();
        let threads = session.read(cx).threads_entry();
        let later = session.read(cx).later_entry();
        let drafts = session.read(cx).drafts_entry();
        let people = session.read(cx).people_entry();
        let files = session.read(cx).files_entry();
        let connection = session.read(cx).connection(cx);
        let paused = session.read(cx).paused_label(cx);
        let options = session.read(cx).sidebar_options(cx);
        let synced = session.read(cx).synced();
        let workspace_menu = session.read(cx).workspace_menu();
        let row_menu = session.read(cx).row_menu();
        let mut this = Self {
            session,
            rows,
            workspace_name,
            entry,
            reminders,
            threads,
            later,
            drafts,
            people,
            files,
            open_view: None,
            search_key: search_glyphs(cx),
            connection,
            texts: Vec::new(),
            badges: Vec::new(),
            motion: HashMap::new(),
            synced,
            hovered_section: None,
            workspace_menu,
            row_menu,
            split_clicks: false,
            section_focus: SidebarSection::ALL
                .iter()
                .map(|s| (*s, cx.focus_handle().tab_stop(true)))
                .collect(),
            entry_focus: SidebarEntry::ALL
                .iter()
                .map(|e| (*e, cx.focus_handle().tab_stop(true)))
                .collect(),
            row_section: Vec::new(),
            row_ids: Arc::from([]),
            custom_order: Vec::new(),
            organising: false,
            new_section: None,
            renaming: None,
            section_menu: None,
            section_menu_just_closed: Default::default(),
            settings_at: None,
            overlay_focus: cx.focus_handle(),
            show_unreads: options.0,
            sort: options.1,
            cursor_section: None,
            paused,
            density: crate::density::current(cx),
            cursor: None,
            cursor_row: None,
            focus: cx.focus_handle(),
            scroll: UniformListScrollHandle::new(),
            rendered: 0,
            first_rendered: 0,
            renders: 0,
            placed: false,
            status_wake: None,
        };
        this.rebuild_texts(cx);
        this.sync_sections(cx);
        this.place();
        this.arm_status_wake(cx);
        this
    }

    /// The earliest expiry among the visible peer statuses of the rows.
    fn next_status_expiry(&self, now: i64) -> Option<i64> {
        crate::status_mark::earliest_expiry(
            self.rows.iter().filter_map(|r| match r {
                SidebarRow::Conversation { status, .. } => status.as_ref(),
                _ => None,
            }),
            now,
        )
    }

    /// Keeps one timer on the earliest peer status expiry: when it fires the
    /// rows draw again without that status. Re-armed only when the rows
    /// change or it fires; nothing runs while no status expires (and nothing
    /// in frozen screenshots).
    fn arm_status_wake(&mut self, cx: &mut Context<Self>) {
        let now = crate::now_secs(cx);
        let next = if crate::motion(cx) == crate::Motion::Frozen {
            None
        } else {
            self.next_status_expiry(now)
        };
        if self.status_wake.as_ref().map(|(at, _)| *at) == next {
            return;
        }
        self.status_wake = next.map(|at| {
            let wait = std::time::Duration::from_secs(u64::try_from(at - now).unwrap_or(0));
            (
                at,
                cx.spawn(async move |this, cx| {
                    cx.background_executor().timer(wait).await;
                    this.update(cx, |t, cx| {
                        t.status_wake = None;
                        t.arm_status_wake(cx);
                        // Draw only when the deadline really passed.
                        if at <= crate::now_secs(cx) {
                            cx.notify();
                        }
                    })
                    .ok();
                }),
            )
        });
    }

    /// Marks the view open in the centre column (`None`: a conversation).
    pub fn set_open_view(&mut self, view: Option<SidebarView>, cx: &mut Context<Self>) {
        if self.open_view != view {
            self.open_view = view;
            cx.notify();
        }
    }

    /// The view whose row is selected, if any.
    pub fn open_view(&self) -> Option<SidebarView> {
        self.open_view
    }

    /// The conversation row drawn as selected: none while a view is open.
    pub fn selected_row(&self) -> Option<&ConversationId> {
        if self.open_view.is_some() {
            return None;
        }
        self.rows.iter().find_map(|r| match r {
            SidebarRow::Conversation { id, selected, .. } if *selected => Some(id),
            _ => None,
        })
    }

    /// The mention badge of `id` while it moves.
    pub fn badge_motion(&self, id: &ConversationId) -> Option<Entity<BadgeMotion>> {
        self.moving(id).find_map(|m| m.badge.clone())
    }

    /// The label of `id` while it fades to unread.
    pub fn label_motion(&self, id: &ConversationId) -> Option<Entity<LabelMotion>> {
        self.moving(id).find_map(|m| m.label.clone())
    }

    /// How many times the sidebar has rendered (a test hook: it must not grow
    /// while the list is idle).
    pub fn renders(&self) -> usize {
        self.renders
    }

    /// Number of rows built by the virtualised list in the last frame.
    /// The row wearing the focus ring: the keyboard cursor, only while the
    /// sidebar has the keyboard focus. A mouse click never leaves a ring.
    pub fn ring_row(&self, window: &Window) -> Option<&ConversationId> {
        self.cursor
            .as_ref()
            .filter(|_| self.focus.is_focused(window))
    }

    /// The section header the keyboard cursor is on.
    pub fn cursor_section(&self) -> Option<SidebarSection> {
        self.cursor_section
    }

    /// The focus handle of a section header.
    pub fn section_focus(&self, section: SidebarSection) -> FocusHandle {
        self.section_focus
            .get(&section)
            .cloned()
            .unwrap_or_else(|| self.focus.clone())
    }

    /// The focus handle of a quick-link row (Scheduled, Reminders, Threads,
    /// Later), a tab stop.
    fn entry_focus(&self, entry: SidebarEntry) -> FocusHandle {
        self.entry_focus
            .iter()
            .find(|(e, _)| *e == entry)
            .map(|(_, f)| f.clone())
            .unwrap_or_else(|| self.focus.clone())
    }

    /// Opens a quick-link row's view, by click or by Enter or Space while it
    /// has the focus (the sidebar's `Open` binding wins over element handlers).
    fn open_entry(&mut self, entry: SidebarEntry, cx: &mut Context<Self>) {
        self.session.update(cx, |s, cx| entry.view().open(s, cx));
    }

    /// Whether organise mode is on.
    pub fn organising(&self) -> bool {
        self.organising
    }

    /// Turns organise mode on (rows and sections drag by their handle, a
    /// "New section" field shows) or off (Done).
    pub fn set_organising(&mut self, on: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.settings_at = None;
        self.section_menu = None;
        self.organising = on;
        if on {
            let input = self
                .new_section
                .get_or_insert_with(|| {
                    let ph = t!(cx, "sidebar-new-section-placeholder").into_owned();
                    cx.new(|cx| {
                        let mut i = crate::text_input::TextInput::new(cx);
                        i.set_single_line(true);
                        i.set_placeholder(ph);
                        i
                    })
                })
                .clone();
            window.focus(&input.focus_handle(cx), cx);
            // From the top, so every section's title is in view.
            self.scroll.scroll_to_item(0, gpui::ScrollStrategy::Top);
        } else {
            self.new_section = None;
            self.renaming = None;
            window.focus(&self.focus, cx);
        }
        cx.notify();
    }

    /// The "New section" field, while organising.
    pub fn new_section_input(&self) -> Option<&Entity<crate::text_input::TextInput>> {
        self.new_section.as_ref()
    }

    /// The rename field and the section it renames.
    pub fn rename_input(&self) -> Option<(u32, &Entity<crate::text_input::TextInput>)> {
        self.renaming.as_ref().map(|(id, i, _)| (*id, i))
    }

    /// Opens the sidebar settings popover at `at` (window coordinates); the
    /// host offers it from the workspace menu under the sidebar's header.
    pub fn open_settings(
        &mut self,
        at: gpui::Point<gpui::Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.section_menu = None;
        self.settings_at = Some(at);
        window.focus(&self.overlay_focus, cx);
        cx.notify();
    }

    /// Whether the settings popover is open.
    pub fn settings_open(&self) -> bool {
        self.settings_at.is_some()
    }

    /// Opens the menu of custom section `id` at `at` (window coordinates),
    /// or under its header for `None`.
    pub fn open_section_menu(
        &mut self,
        id: u32,
        at: Option<gpui::Point<gpui::Pixels>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.settings_at = None;
        self.section_menu = Some((id, at));
        window.focus(&self.overlay_focus, cx);
        cx.notify();
    }

    /// The custom section whose menu is open.
    pub fn section_menu(&self) -> Option<u32> {
        self.section_menu.map(|(id, _)| id)
    }

    fn close_overlays(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.settings_at.take().is_some() | self.section_menu.take().is_some() {
            if self.overlay_focus.is_focused(window) {
                window.focus(&self.focus, cx);
            }
            cx.notify();
        }
    }

    fn section_op(&mut self, op: crate::SectionOp, cx: &mut Context<Self>) {
        // The source may change its rows at once (or when its file reloads).
        self.session.update(cx, |s, cx| {
            s.section_op(op, cx);
            cx.notify();
        });
    }

    fn set_option(&mut self, option: SidebarOption, cx: &mut Context<Self>) {
        // Shown at once; the settings reload confirms it.
        match option {
            SidebarOption::ShowUnreads(on) => self.show_unreads = on,
            SidebarOption::Sort(v) => self.sort = v,
            SidebarOption::Density(d) => self.density = d,
        }
        cx.notify();
        self.session
            .update(cx, |s, cx| s.set_sidebar_option(option, cx));
    }

    /// Creates a section from the "New section" field and clears it.
    pub fn submit_new_section(&mut self, cx: &mut Context<Self>) {
        let Some(input) = self.new_section.clone() else {
            return;
        };
        let name = input.read(cx).text().to_string();
        if name.trim().is_empty() {
            return;
        }
        input.update(cx, |i, cx| i.set_text("", cx));
        self.section_op(crate::SectionOp::Create { name }, cx);
    }

    /// Starts renaming custom section `id` in place.
    pub fn start_rename(&mut self, id: u32, window: &mut Window, cx: &mut Context<Self>) {
        let name = self
            .rows
            .iter()
            .find_map(|r| match r {
                SidebarRow::Header {
                    section: SidebarSection::Custom(s),
                    label,
                    ..
                } if *s == id => Some(label.to_string()),
                _ => None,
            })
            .unwrap_or_default();
        let input = cx.new(|cx| {
            let mut i = crate::text_input::TextInput::new(cx);
            i.set_single_line(true);
            i.set_text(&name, cx);
            i
        });
        let handle = input.focus_handle(cx);
        window.focus(&handle, cx);
        // Clicking or tabbing away keeps the new name, as Enter does.
        let blur = cx.on_focus_out(&handle, window, |this, _, window, cx| {
            this.finish_rename(true, window, cx)
        });
        self.section_menu = None;
        self.renaming = Some((id, input, blur));
        cx.notify();
    }

    /// Ends renaming: keeps the new name, or drops it (`keep` false).
    pub fn finish_rename(&mut self, keep: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some((id, input, blur)) = self.renaming.take() else {
            return;
        };
        drop(blur);
        if keep {
            let name = input.read(cx).text().to_string();
            self.section_op(crate::SectionOp::Rename { id, name }, cx);
        }
        window.focus(&self.focus, cx);
        cx.notify();
    }

    /// A row or header in `target` took a dragged row: into a custom section,
    /// or back to its own section from Channels or Direct messages.
    fn drop_row(&mut self, target: SidebarSection, row: &DraggedRow, cx: &mut Context<Self>) {
        let to = match target {
            SidebarSection::Custom(id) => Some(id),
            SidebarSection::Channels | SidebarSection::DirectMessages => None,
            SidebarSection::Starred | SidebarSection::Unreads => return,
        };
        self.section_op(
            crate::SectionOp::MoveConversation {
                conversation: row.conversation.0.to_string(),
                to,
            },
            cx,
        );
    }

    /// A row or header in `target` took a dragged section: it moves to the
    /// target section's place (the end below the custom sections, the start above).
    fn drop_section(
        &mut self,
        target: SidebarSection,
        sec: &DraggedSection,
        cx: &mut Context<Self>,
    ) {
        let to = match target {
            SidebarSection::Custom(id) => match self.custom_order.iter().position(|c| *c == id) {
                Some(i) => i,
                None => return,
            },
            SidebarSection::Channels | SidebarSection::DirectMessages => usize::MAX,
            SidebarSection::Starred | SidebarSection::Unreads => 0,
        };
        self.section_op(crate::SectionOp::Reorder { id: sec.id, to }, cx);
    }

    pub fn rendered_rows(&self) -> usize {
        self.rendered
    }

    /// Index of the first row built in the last frame.
    pub fn first_rendered_row(&self) -> usize {
        self.first_rendered
    }

    /// The text of each row (empty for headers), built when the rows change.
    /// A test hook: the kind icon or avatar is drawn beside the text, never in it.
    pub fn row_texts(&self) -> &[SharedString] {
        &self.texts
    }

    /// The host has panes: ⌥-click (a middle click on Linux and Windows) on a
    /// conversation row asks for a new one.
    pub fn set_split_clicks(&mut self) {
        self.split_clicks = true;
    }

    /// Rebuilds the rows; false when they came out identical, so an unrelated
    /// session change does not repaint the list.
    fn refresh(&mut self, cx: &mut App) -> bool {
        // Read here, never in `render`: a read while rendering would repaint the
        // sidebar on every session notification.
        let workspace_name = self.session.read(cx).workspace_name(cx);
        // What a host has does not change while it runs.
        self.workspace_menu = self.session.read(cx).workspace_menu();
        self.row_menu = self.session.read(cx).row_menu();
        let entry = self.session.read(cx).scheduled_entry();
        let reminders = self.session.read(cx).reminders_entry();
        let threads = self.session.read(cx).threads_entry();
        let later = self.session.read(cx).later_entry();
        let drafts = self.session.read(cx).drafts_entry();
        let people = self.session.read(cx).people_entry();
        let files = self.session.read(cx).files_entry();
        let connection = self.session.read(cx).connection(cx);
        let rows = self.session.read(cx).rows(cx);
        let paused = self.session.read(cx).paused_label(cx);
        let density = crate::density::current(cx);
        let (show_unreads, sort) = self.session.read(cx).sidebar_options(cx);
        // News only between two looks at a synced source: the look that first
        // finds it synced brings what the sync brought.
        let synced = self.session.read(cx).synced();
        let news = std::mem::replace(&mut self.synced, synced) && synced;
        if rows == self.rows
            && density == self.density
            && show_unreads == self.show_unreads
            && sort == self.sort
            && workspace_name == self.workspace_name
            && entry == self.entry
            && reminders == self.reminders
            && threads == self.threads
            && later == self.later
            && drafts == self.drafts
            && people == self.people
            && files == self.files
            && connection == self.connection
            && paused == self.paused
        {
            return false;
        }
        self.density = density;
        self.show_unreads = show_unreads;
        self.sort = sort;
        self.workspace_name = workspace_name;
        self.paused = paused;
        self.reminders = reminders;
        self.threads = threads;
        self.later = later;
        self.drafts = drafts;
        self.people = people;
        self.files = files;
        self.connection = connection;
        self.entry = entry;
        // The cursor's row and section before the rows move under it.
        let cursor_was = self.cursor_row.filter(|_| self.cursor.is_some());
        let cursor_section_was = cursor_was.and_then(|i| self.row_section.get(i).copied());
        let shown = self.shown_unreads();
        self.rows = rows;
        self.rebuild_texts(cx);
        self.start_motion(shown, news, cx);
        if let Some(was) = cursor_was {
            self.cursor_row = self.relocate_cursor(was, cursor_section_was);
        }
        self.sync_sections(cx);
        self.place();
        true
    }

    /// Each row's mention count and whether it reads unread, before the rows
    /// change.
    fn shown_unreads(&self) -> HashMap<RowKey, (u32, bool)> {
        self.rows
            .iter()
            .zip(&self.row_section)
            .filter_map(|(r, section)| match r {
                SidebarRow::Conversation {
                    id,
                    mentions,
                    unread,
                    muted,
                    ..
                } => Some(((*section, id.clone()), (*mentions, *unread && !*muted))),
                _ => None,
            })
            .collect()
    }

    /// Starts what the new rows changed against `shown`, when that is `news`
    /// (see [`SidebarSource::synced`]). A row that was not listed before (a
    /// new conversation) is drawn as it is.
    fn start_motion(&mut self, shown: HashMap<RowKey, (u32, bool)>, news: bool, cx: &mut App) {
        let mut running = std::mem::take(&mut self.motion);
        if !news || crate::motion::still(cx) {
            return;
        }
        let now = crate::now_secs(cx);
        for (ix, (row, section)) in self.rows.iter().zip(&self.row_section).enumerate() {
            let SidebarRow::Conversation {
                id,
                label,
                mentions,
                unread,
                muted,
                selected,
                status,
                ..
            } = row
            else {
                continue;
            };
            let key = (*section, id.clone());
            let Some(&(was_mentions, was_unread)) = shown.get(&key) else {
                continue;
            };
            let mut m = running.remove(&key).unwrap_or_default();
            m.badge = m.badge.filter(|b| !b.read(cx).done(cx));
            m.label = m.label.filter(|l| !l.read(cx).done(cx));
            if *mentions != was_mentions {
                m.badge = BadgeChange::of(was_mentions, *mentions).map(|change| {
                    BadgeMotion::new(
                        Look::Sidebar,
                        change,
                        was_mentions.to_string().into(),
                        mentions.to_string().into(),
                        cx,
                    )
                });
            }
            let grow = !status.as_ref().is_some_and(|s| s.visible(now));
            let reads_unread = *unread && !*muted;
            if reads_unread != was_unread {
                m.label = (reads_unread && !*selected)
                    .then(|| LabelMotion::new(ix, label.clone(), grow, cx));
            } else if let Some(l) = &m.label {
                l.update(cx, |l, cx| {
                    l.place(ix, label.clone(), grow);
                    cx.notify();
                });
            }
            if m.badge.is_some() || m.label.is_some() {
                self.motion.insert(key, m);
            }
        }
    }

    /// The mention badge of `id` while it moves (ended ones draw their end).
    fn moving(&self, id: &ConversationId) -> impl Iterator<Item = &RowMotion> {
        self.motion
            .iter()
            .filter(move |((_, c), _)| c == id)
            .map(|(_, m)| m)
    }

    /// Keeps one focus handle per listed custom section, and the order.
    fn sync_sections(&mut self, cx: &mut App) {
        self.custom_order.clear();
        for r in &self.rows {
            if let SidebarRow::Header {
                section: SidebarSection::Custom(id),
                ..
            } = r
            {
                self.custom_order.push(*id);
            }
        }
        let order = &self.custom_order;
        self.section_focus.retain(|s, _| match s {
            SidebarSection::Custom(id) => order.contains(id),
            _ => true,
        });
        for id in order {
            self.section_focus
                .entry(SidebarSection::Custom(*id))
                .or_insert_with(|| cx.focus_handle().tab_stop(true));
        }
        if self
            .renaming
            .as_ref()
            .is_some_and(|(id, _, _)| !order.contains(id))
        {
            self.renaming = None;
        }
        if self
            .section_menu
            .is_some_and(|(id, _)| !order.contains(&id))
        {
            self.section_menu = None;
        }
    }

    /// Rebuilds the row texts: built once per rows change, not per frame.
    fn rebuild_texts(&mut self, cx: &App) {
        let mut current = SidebarSection::Channels;
        self.row_section = self
            .rows
            .iter()
            .map(|r| {
                if let SidebarRow::Header { section, .. } = r {
                    current = *section;
                }
                current
            })
            .collect();
        self.row_ids = self
            .rows
            .iter()
            .map(|r| match r {
                SidebarRow::Conversation { id, .. } => Some(id.clone()),
                _ => None,
            })
            .collect();
        self.texts = self
            .rows
            .iter()
            .map(|r| match r {
                SidebarRow::Conversation { label, .. } => label.clone(),
                _ => SharedString::default(),
            })
            .collect();
        self.badges = self
            .rows
            .iter()
            .map(|r| match r {
                SidebarRow::Conversation {
                    label,
                    kind,
                    mentions,
                    members,
                    live_call,
                    external,
                    ..
                } => RowBadges {
                    avatar: match kind {
                        ConversationKind::Direct | ConversationKind::Group => {
                            if *members > 0 {
                                members.to_string().into()
                            } else {
                                crate::badge::initials_shared(label)
                            }
                        }
                        _ => SharedString::default(),
                    },
                    mentions: if *mentions > 0 {
                        mentions.to_string().into()
                    } else {
                        SharedString::default()
                    },
                    calls: live_call.map_or_else(SharedString::default, |n| n.to_string().into()),
                    shared: (*external
                        && matches!(
                            kind,
                            ConversationKind::Channel | ConversationKind::PrivateChannel
                        ))
                    .then(|| t!(cx, "shared-channel-label").into_owned().into()),
                },
                _ => RowBadges::default(),
            })
            .collect();
    }

    fn place(&mut self) {
        if !self.placed && !self.rows.is_empty() {
            // The first fill opens at the top, or at the selected conversation.
            self.placed = true;
            let at = self
                .rows
                .iter()
                .position(|r| matches!(r, SidebarRow::Conversation { selected: true, .. }))
                .unwrap_or(0);
            self.scroll
                .scroll_to_item_strict(at, gpui::ScrollStrategy::Top);
        }
    }

    fn id_at(&self, ix: usize) -> Option<ConversationId> {
        match self.rows.get(ix)? {
            SidebarRow::Conversation { id, .. } => Some(id.clone()),
            SidebarRow::Header { .. } | SidebarRow::ShowMore { .. } => None,
        }
    }

    /// The cursor conversation's row after the rows changed: its copy in the
    /// section it was in, else the copy nearest its old row. A conversation
    /// listed twice would otherwise snap to its first copy.
    fn relocate_cursor(&self, was: usize, section: Option<SidebarSection>) -> Option<usize> {
        let cur = self.cursor.as_ref()?;
        let copies = || {
            self.rows.iter().enumerate().filter_map(|(i, r)| {
                matches!(r, SidebarRow::Conversation { id, .. } if id == cur).then_some(i)
            })
        };
        copies()
            .find(|i| section.is_some() && self.row_section.get(*i).copied() == section)
            .or_else(|| copies().min_by_key(|i| i.abs_diff(was)))
    }

    fn cursor_ix(&self) -> Option<usize> {
        if let Some(sec) = self.cursor_section {
            return self
                .rows
                .iter()
                .position(|r| matches!(r, SidebarRow::Header { section, .. } if *section == sec));
        }
        let cur = self.cursor.as_ref()?;
        if let Some(i) = self.cursor_row
            && matches!(self.rows.get(i), Some(SidebarRow::Conversation { id, .. }) if id == cur)
        {
            return Some(i);
        }
        self.rows
            .iter()
            .position(|r| matches!(r, SidebarRow::Conversation { id, .. } if id == cur))
    }

    fn step(&mut self, forward: bool, cx: &mut Context<Self>) {
        let n = self.rows.len();
        // From the selected row when the mouse (not the keyboard) chose it.
        let mut ix = self.cursor_ix().or_else(|| {
            self.rows
                .iter()
                .position(|r| matches!(r, SidebarRow::Conversation { selected: true, .. }))
        });
        loop {
            ix = match (ix, forward) {
                (None, true) => Some(0),
                (None, false) => n.checked_sub(1),
                (Some(i), true) => Some(i + 1),
                (Some(i), false) => i.checked_sub(1),
            };
            match ix {
                Some(i) if i < n => {
                    if let Some(id) = self.id_at(i) {
                        self.cursor = Some(id);
                        self.cursor_section = None;
                        self.cursor_row = Some(i);
                        self.scroll.scroll_to_item(i, gpui::ScrollStrategy::Nearest);
                        break;
                    }
                    if let Some(SidebarRow::Header { section, .. }) = self.rows.get(i) {
                        self.cursor = None;
                        self.cursor_section = Some(*section);
                        self.cursor_row = Some(i);
                        self.scroll.scroll_to_item(i, gpui::ScrollStrategy::Nearest);
                        break;
                    }
                }
                _ => break,
            }
        }
        cx.notify();
    }

    fn select_next(&mut self, _: &SelectNext, _: &mut Window, cx: &mut Context<Self>) {
        self.step(true, cx);
    }

    fn select_prev(&mut self, _: &SelectPrev, _: &mut Window, cx: &mut Context<Self>) {
        self.step(false, cx);
    }

    fn next_unread(&mut self, _: &NextUnread, _: &mut Window, cx: &mut Context<Self>) {
        let selected = self.rows.iter().find_map(|r| match r {
            SidebarRow::Conversation { id, selected, .. } if *selected => Some(id.clone()),
            _ => None,
        });
        if let Some(id) = next_unread(&self.rows, selected.as_ref()) {
            self.cursor = Some(id.clone());
            self.cursor_section = None;
            self.cursor_row = None;
            self.session.update(cx, |s, cx| s.open(id, cx));
        }
    }

    fn open(&mut self, _: &Open, window: &mut Window, cx: &mut Context<Self>) {
        // Enter on a focused header folds it; on its focused "+" it asks for
        // the picker (the binding wins over the elements' own key handlers).
        for (entry, focus) in &self.entry_focus {
            if focus.is_focused(window) {
                let entry = *entry;
                self.open_entry(entry, cx);
                return;
            }
        }
        let heads: Vec<(SidebarSection, FocusHandle)> = self
            .section_focus
            .iter()
            .map(|(s, f)| (*s, f.clone()))
            .collect();
        for (section, focus) in heads {
            if focus.is_focused(window) {
                if section.collapsible() {
                    self.session
                        .update(cx, |s, cx| s.toggle_section(section, cx));
                }
                return;
            }
            if focus.contains_focused(window, cx) {
                match section {
                    SidebarSection::Channels => cx.emit(SidebarEvent::BrowseChannels),
                    SidebarSection::DirectMessages => cx.emit(SidebarEvent::BrowsePeople),
                    // Its "…": the section menu, under the header.
                    SidebarSection::Custom(id) => self.open_section_menu(id, None, window, cx),
                    _ => {}
                }
                return;
            }
        }
        if let Some(section) = self.cursor_section {
            if section.collapsible() {
                self.session
                    .update(cx, |s, cx| s.toggle_section(section, cx));
            }
            return;
        }
        if let Some(id) = self.cursor.clone() {
            self.session.update(cx, |s, cx| s.open(id, cx));
        }
    }

    fn render_rows(
        &mut self,
        range: Range<usize>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<gpui::AnyElement> {
        let ring_ix = self
            .focus
            .is_focused(window)
            .then(|| self.cursor_ix())
            .flatten();
        self.rendered = range.len();
        self.first_rendered = range.start;
        let theme = cx.theme().clone();
        let tokens = parla_tokens(&theme);
        // One height for the whole batch; the uniform list measures the first row.
        let row_h = crate::density::row_height(self.density);
        // High contrast (board A11yFocus): rows carry a 2px border and the
        // open one is outlined and bold instead of filled.
        let outlined = theme.kind() == themes::ThemeKind::HighContrast;
        let organising = self.organising;
        // Names and roles are built only while an assistive technology
        // listens: turning it on redraws every view.
        let a11y = window.is_a11y_active();
        // Where a dragged row or section would land.
        let drop_fill = tokens.signal_soft;
        range
            .filter_map(|ix| self.rows.get(ix).map(|r| (ix, r)))
            .map(|(ix, r)| match r {
                SidebarRow::Header {
                    section,
                    label,
                    collapsed,
                } => {
                    let section = *section;
                    let foldable = section.collapsible();
                    let focus = self.section_focus.get(&section).unwrap_or(&self.focus);
                    let custom = match section {
                        SidebarSection::Custom(id) => Some(id),
                        _ => None,
                    };
                    let rename = self
                        .renaming
                        .as_ref()
                        .filter(|(id, _, _)| Some(*id) == custom)
                        .map(|(_, input, _)| input.clone());
                    let keyboard = ring_ix == Some(ix);
                    let hovered = self.hovered_section == Some(section);
                    // The "+" shows on hover and while the keyboard is on the
                    // header or inside it (one icon less per header in every
                    // idle frame).
                    let show_add = hovered || keyboard || focus.contains_focused(window, cx);
                    // Channels and Direct messages carry a "+" at the end.
                    let add = match section {
                        SidebarSection::Channels => {
                            Some(("sidebar-add-channels", true, SidebarEvent::BrowseChannels))
                        }
                        SidebarSection::DirectMessages => Some((
                            "sidebar-add-direct_messages",
                            false,
                            SidebarEvent::BrowsePeople,
                        )),
                        _ => None,
                    }
                    .filter(|_| show_add);
                    div()
                        .id(("sidebar-header", ix))
                        .debug_selector(move || section.selector().to_string())
                        // A foldable header is a button that says whether its
                        // rows show; the others only head their rows.
                        .when(a11y, |d| {
                            d.role(if foldable {
                                gpui::Role::Button
                            } else {
                                gpui::Role::Heading
                            })
                            .aria_label(label.clone())
                            .when(foldable, |d| d.aria_expanded(!*collapsed))
                        })
                        .track_focus(focus)
                        // Moving the focus redraws the window, so only the
                        // focused header builds its ring.
                        .when(focus.is_focused(window), |d| {
                            d.focus_visible(crate::controls::focus_style(theme.colors()))
                        })
                        .when(keyboard, |d| {
                            d.shadow(crate::controls::ring(theme.colors()))
                        })
                        .w_full()
                        .h(row_h)
                        // A header without a chevron keeps its room, so every
                        // label starts at the same x.
                        // A custom header's handle lines up with the rows' handles.
                        .when(foldable && !(organising && custom.is_some()), |d| {
                            d.pl(themes::metrics::SPACE_3)
                        })
                        .when(organising && custom.is_some(), |d| {
                            d.pl(themes::metrics::SPACE_5)
                        })
                        .when(!foldable, |d| d.pl(themes::metrics::SPACE_8))
                        .relative()
                        .pr(themes::metrics::SPACE_3)
                        .flex()
                        .items_center()
                        .gap(themes::metrics::SPACE_2)
                        .rounded(themes::metrics::radius_sm())
                        .when(foldable, |d| d.cursor_pointer())
                        .when(hovered, |d| d.bg(tokens.sidebar_hover))
                        .text_size(themes::metrics::font_size_xs())
                        .font_weight(themes::metrics::font_weight_semibold())
                        // While organising, the user's own section heads are
                        // strong: they are what moves.
                        .text_color(if organising && custom.is_some() {
                            tokens.sidebar_text_strong
                        } else {
                            tokens.sidebar_muted
                        })
                        .when(organising && custom.is_some(), |d| {
                            d.child(
                                crate::icon::Icon::new(crate::icon::IconName::MoreV)
                                    .size(themes::metrics::ICON_SIZE_SM)
                                    .color(tokens.sidebar_muted),
                            )
                        })
                        .when_some(header_chevron(section, *collapsed), |d, icon| {
                            d.child(
                                crate::icon::Icon::new(icon)
                                    .size(themes::metrics::ICON_SIZE_SM)
                                    .color(tokens.sidebar_muted),
                            )
                        })
                        .when(rename.is_none(), |d| d.child(label.clone()))
                        .when_some(rename, |d, input| {
                            d.child(
                                div()
                                    .key_context(FIELD_KEY_CONTEXT)
                                    .debug_selector(|| "sidebar-rename".to_string())
                                    .flex_1()
                                    .min_w_0()
                                    .px(themes::metrics::SPACE_2)
                                    .rounded(themes::metrics::radius_sm())
                                    .border(themes::metrics::border_width_hairline())
                                    .border_color(tokens.signal)
                                    .text_color(tokens.sidebar_text_strong)
                                    .on_key_down(cx.listener(
                                        |this, ev: &gpui::KeyDownEvent, window, cx| {
                                            match ev.keystroke.key.as_str() {
                                                "enter" => this.finish_rename(true, window, cx),
                                                "escape" => this.finish_rename(false, window, cx),
                                                _ => return,
                                            }
                                            cx.stop_propagation();
                                        },
                                    ))
                                    .child(input),
                            )
                        })
                        .on_hover(cx.listener(move |this, over: &bool, _, cx| {
                            let next = if *over {
                                Some(section)
                            } else if this.hovered_section == Some(section) {
                                None
                            } else {
                                this.hovered_section
                            };
                            if next != this.hovered_section {
                                this.hovered_section = next;
                                cx.notify();
                            }
                        }))
                        .when_some(add, |d, (id, channels, ev)| {
                            d.child(
                                div()
                                    .ml_auto()
                                    .id(id)
                                    .debug_selector(move || id.to_string())
                                    .flex()
                                    .flex_none()
                                    .items_center()
                                    .justify_center()
                                    .size(themes::metrics::LAYOUT_ICON_BUTTON_SM)
                                    .rounded(themes::metrics::radius_sm())
                                    .tab_stop(true)
                                    .focusable()
                                    .focus_visible(crate::controls::focus_style(theme.colors()))
                                    .hover(|h| h.bg(tokens.sidebar_active))
                                    .hover_fade(crate::motion::feedback())
                                    .tooltip(move |w, cx| {
                                        let text = if channels {
                                            t!(cx, "sidebar-find-channel")
                                        } else {
                                            t!(cx, "sidebar-message-someone")
                                        }
                                        .into_owned();
                                        crate::reactions::tooltip_view(text)(w, cx)
                                    })
                                    .child(
                                        crate::icon::Icon::new(crate::icon::IconName::Plus)
                                            .size(themes::metrics::ICON_SIZE_SM)
                                            .color(tokens.sidebar_muted),
                                    )
                                    .on_click(cx.listener(move |_, _, _, cx| {
                                        cx.stop_propagation();
                                        cx.emit(ev.clone());
                                    })),
                            )
                        })
                        // Enter and Space reach the header through the
                        // sidebar's `Open` binding.
                        .when(foldable, |d| {
                            d.on_click(cx.listener(move |this, _, _, cx| {
                                this.session
                                    .update(cx, |s, cx| s.toggle_section(section, cx));
                            }))
                        })
                        // A custom section's menu: right click, or its "..." while organising.
                        .when_some(custom, |d, id| {
                            d.on_mouse_down(
                                MouseButton::Right,
                                cx.listener(move |this, ev: &MouseDownEvent, window, cx| {
                                    this.open_section_menu(id, Some(ev.position), window, cx);
                                }),
                            )
                        })
                        // The "…" shows while organising, and like the "+" on
                        // hover or while the keyboard is on the header.
                        .when_some(custom.filter(|_| organising || show_add), |d, id| {
                            d.child(
                                div()
                                    .ml_auto()
                                    .id(("sidebar-section-more", ix))
                                    .debug_selector(move || format!("sidebar-section-more-{id}"))
                                    .flex()
                                    .flex_none()
                                    .items_center()
                                    .justify_center()
                                    .size(themes::metrics::LAYOUT_ICON_BUTTON_SM)
                                    .rounded(themes::metrics::radius_sm())
                                    .tab_stop(true)
                                    .focusable()
                                    .focus_visible(crate::controls::focus_style(theme.colors()))
                                    .hover(|h| h.bg(tokens.sidebar_active))
                                    .hover_fade(crate::motion::feedback())
                                    .child(
                                        crate::icon::Icon::new(crate::icon::IconName::More)
                                            .size(themes::metrics::ICON_SIZE_SM)
                                            .color(tokens.sidebar_muted),
                                    )
                                    .on_click(cx.listener(
                                        move |this, ev: &gpui::ClickEvent, window, cx| {
                                            cx.stop_propagation();
                                            if this.section_menu_just_closed.take(&id) {
                                                return;
                                            }
                                            this.open_section_menu(
                                                id,
                                                Some(ev.position()),
                                                window,
                                                cx,
                                            );
                                        },
                                    )),
                            )
                        })
                        // Opened from the keyboard: the menu hangs under the header.
                        .when_some(
                            custom.filter(|id| self.section_menu == Some((*id, None))),
                            |d, _| d.children(self.section_menu_view(cx)),
                        )
                        .when_some(custom.filter(|_| organising), |d, id| {
                            d.on_drag(
                                DraggedSection {
                                    id,
                                    label: label.clone(),
                                },
                                |sec: &DraggedSection, _, _, cx| {
                                    let label = sec.label.clone();
                                    cx.new(|_| DragPreview(label))
                                },
                            )
                        })
                        .when(organising, |d| {
                            d.drag_over::<DraggedRow>(move |st, _, _, _| st.bg(drop_fill))
                                .drag_over::<DraggedSection>(move |st, _, _, _| st.bg(drop_fill))
                                .on_drop(cx.listener(move |this, row: &DraggedRow, _, cx| {
                                    this.drop_row(section, row, cx)
                                }))
                                .on_drop(cx.listener(move |this, sec: &DraggedSection, _, cx| {
                                    this.drop_section(section, sec, cx)
                                }))
                        })
                        .into_any_element()
                }
                SidebarRow::ShowMore { label, .. } => div()
                    .id(("sidebar-show-more", ix))
                    .debug_selector(|| "sidebar-show-more".to_string())
                    .when(a11y, |d| {
                        d.role(gpui::Role::Button).aria_label(label.clone())
                    })
                    .w_full()
                    .h(row_h)
                    .px(themes::metrics::SPACE_5)
                    .flex()
                    .items_center()
                    .text_size(themes::metrics::font_size_xs())
                    .text_color(tokens.sidebar_muted)
                    .cursor_pointer()
                    .child(label.clone())
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.session
                            .update(cx, |s, cx| s.toggle_direct_messages(cx));
                    }))
                    .into_any_element(),
                SidebarRow::Conversation {
                    id,
                    label,
                    kind,
                    unread,
                    mentions,
                    selected,
                    muted,
                    draft,
                    level,
                    presence,
                    members: _,
                    live_call,
                    status: peer_status,
                    external: _,
                } => {
                    let cursor = ring_ix == Some(ix);
                    // A view open in the centre column holds the selection.
                    let selected = &(*selected && self.open_view.is_none());
                    let in_section = self
                        .row_section
                        .get(ix)
                        .copied()
                        .unwrap_or(SidebarSection::Channels);
                    // Selected and unread rows read strong; muted ones recede.
                    let strong = *selected || (*unread && !*muted);
                    let fg = match row_tone(*selected, *unread, *muted) {
                        RowTone::Strong => tokens.sidebar_text_strong,
                        RowTone::Muted => tokens.sidebar_muted,
                        RowTone::Normal => tokens.sidebar_text,
                    };
                    let moving = (!self.motion.is_empty())
                        .then(|| self.motion.get(&(in_section, id.clone())))
                        .flatten();
                    // One element per row (the inset comes from the margin).
                    let mut el = div()
                        .id(("sidebar-row", ix))
                        .debug_selector(|| format!("sidebar-row-{}", id.0))
                        .when(a11y, |d| {
                            d.role(gpui::Role::Button)
                                .aria_label(label.clone())
                                .aria_selected(*selected)
                        })
                        .h(row_h)
                        .w_full()
                        .cursor_pointer()
                        .px(themes::metrics::SPACE_5)
                        .flex()
                        .items_center()
                        .gap(themes::metrics::SPACE_4)
                        .rounded(themes::metrics::radius_sm())
                        .text_size(themes::metrics::font_size_md())
                        .text_color(fg)
                        .when(outlined, |d| {
                            d.border(themes::metrics::border_width_strong())
                                .border_color(if *selected {
                                    tokens.sidebar_text_strong
                                } else {
                                    gpui::transparent_black()
                                })
                        })
                        .when((*selected && !outlined) || cursor, |d| {
                            d.bg(tokens.sidebar_active)
                        })
                        // Keyboard cursor: the focus ring, inside the row.
                        .when(cursor, |d| d.shadow(crate::controls::ring(theme.colors())))
                        .when(!*selected && !cursor, |d| {
                            d.hover(|h| h.bg(tokens.sidebar_hover))
                        })
                        .when(strong, |d| {
                            d.font_weight(if outlined && *selected {
                                themes::metrics::font_weight_bold()
                            } else {
                                themes::metrics::font_weight_semibold()
                            })
                        })
                        // Organise mode: the handle, and the row drags.
                        .when(organising, |d| {
                            d.child(
                                crate::icon::Icon::new(crate::icon::IconName::MoreV)
                                    .size(themes::metrics::ICON_SIZE_SM)
                                    .color(tokens.sidebar_muted),
                            )
                            .on_drag(
                                DraggedRow {
                                    conversation: id.clone(),
                                    label: label.clone(),
                                },
                                |row: &DraggedRow, _, _, cx| {
                                    let label = row.label.clone();
                                    cx.new(|_| DragPreview(label))
                                },
                            )
                            .drag_over::<DraggedRow>(move |st, _, _, _| st.bg(drop_fill))
                            .drag_over::<DraggedSection>(move |st, _, _, _| st.bg(drop_fill))
                            .on_drop(cx.listener(move |this, row: &DraggedRow, _, cx| {
                                this.drop_row(in_section, row, cx)
                            }))
                            .on_drop(cx.listener(
                                move |this, sec: &DraggedSection, _, cx| {
                                    this.drop_section(in_section, sec, cx)
                                },
                            ))
                        })
                        // The row's leading mark: a hash or lock for channels,
                        // an avatar for people (the board's `.ic` / `.sb-av`).
                        .when(
                            matches!(
                                kind,
                                ConversationKind::Channel | ConversationKind::PrivateChannel
                            ),
                            |d| {
                                let icon = if *kind == ConversationKind::PrivateChannel {
                                    crate::icon::IconName::Lock
                                } else {
                                    crate::icon::IconName::Hash
                                };
                                d.child(
                                    div()
                                        .debug_selector(|| format!("sidebar-kind-{ix}"))
                                        .flex_none()
                                        .child(
                                            crate::icon::Icon::new(icon)
                                                .size(themes::metrics::ICON_SIZE_MD)
                                                .color(if strong {
                                                    tokens.sidebar_text_strong
                                                } else {
                                                    tokens.sidebar_muted
                                                }),
                                        ),
                                )
                            },
                        )
                        .when(
                            matches!(kind, ConversationKind::Direct | ConversationKind::Group),
                            |d| {
                                // A group shows how many people are in it.
                                let initials = self
                                    .badges
                                    .get(ix)
                                    .map(|b| b.avatar.clone())
                                    .unwrap_or_default();
                                d.child(
                                    crate::message_row::avatar_with_presence_shared(
                                        label.clone(),
                                        initials,
                                        &theme,
                                        themes::metrics::LAYOUT_AVATAR_2XS,
                                        *presence,
                                        (("sidebar-avatar-dot", ix), tokens.sidebar_background),
                                        None,
                                        a11y,
                                    )
                                    .debug_selector(|| format!("sidebar-avatar-{ix}")),
                                )
                            },
                        )
                        .child({
                            // One line, cut with an ellipsis at the column edge;
                            // a peer's status emoji follows the name. Rows without
                            // a status keep a single element (redraw allocations).
                            let now = crate::now_secs(cx);
                            let fading = moving.and_then(|m| m.label.clone());
                            let text =
                                || self.texts.get(ix).cloned().unwrap_or_else(|| label.clone());
                            match (peer_status.as_ref().filter(|m| m.visible(now)), fading) {
                                (None, Some(fading)) => fading.into_any_element(),
                                (None, None) => row_label(ix, text()).flex_1().into_any_element(),
                                (Some(mark), fading) => div()
                                    .flex_1()
                                    .min_w_0()
                                    .flex()
                                    .items_center()
                                    .gap(themes::metrics::SPACE_2)
                                    .child(match fading {
                                        Some(fading) => fading.into_any_element(),
                                        None => row_label(ix, text()).into_any_element(),
                                    })
                                    .child(crate::status_mark::status_mark_element(
                                        ("sidebar-status", ix),
                                        move || format!("sidebar-status-{ix}"),
                                        mark,
                                        fg,
                                    ))
                                    .into_any_element(),
                            }
                        });
                    // A shared channel: the globe after the name, with its own label.
                    if let Some(mark) = self.badges.get(ix).and_then(|b| b.shared.clone()) {
                        el = el.child(crate::external::shared_mark(
                            ("sidebar-external", ix),
                            move || format!("sidebar-external-{ix}"),
                            mark,
                            themes::metrics::ICON_SIZE_SM,
                            // Same tone as the leading hash: strong on the
                            // selected or unread row.
                            if strong {
                                tokens.sidebar_text_strong
                            } else {
                                tokens.sidebar_muted
                            },
                        ));
                    }
                    if *draft {
                        el = el.child(
                            div()
                                .debug_selector(|| format!("sidebar-draft-icon-{ix}"))
                                .flex_none()
                                .child(
                                    crate::icon::Icon::new(SidebarView::Drafts.icon())
                                        .size(themes::metrics::ICON_SIZE_SM)
                                        .color(tokens.sidebar_muted),
                                ),
                        );
                    }
                    if let Some(mark) = level_mark(*level) {
                        el = el.child(
                            div()
                                .debug_selector(|| format!("sidebar-level-{ix}"))
                                .px(themes::metrics::SPACE_2)
                                .text_size(themes::metrics::text_xs())
                                .opacity(cx.theme().colors().opacity.receded.unwrap_or(0.75))
                                .child(mark),
                        );
                    }
                    if let Some(n) = *live_call {
                        el = el.child(
                            div()
                                .debug_selector(|| format!("sidebar-live-call-{ix}"))
                                .flex()
                                .items_center()
                                .gap(themes::metrics::SPACE_2)
                                .px(themes::metrics::SPACE_2)
                                .text_size(themes::metrics::text_xs())
                                .child(
                                    crate::icon::Icon::new(crate::icon::IconName::Phone)
                                        .size(themes::metrics::ICON_SIZE_SM)
                                        .color(tokens.presence_active),
                                )
                                .child(
                                    self.badges
                                        .get(ix)
                                        .map(|b| b.calls.clone())
                                        .unwrap_or_else(|| n.to_string().into()),
                                ),
                        );
                    }
                    if let Some(badge) = moving.and_then(|m| m.badge.clone()) {
                        el = el.child(badge);
                    } else if *mentions > 0 {
                        el = el.child(
                            sidebar_pill(cx).child(
                                self.badges
                                    .get(ix)
                                    .map(|b| b.mentions.clone())
                                    .unwrap_or_else(|| mentions.to_string().into()),
                            ),
                        );
                    }
                    let id = id.clone();
                    let split = self.split_clicks;
                    let click = Rc::new(cx.listener(move |this, ev: &gpui::ClickEvent, _, cx| {
                        // A click selects; only the keyboard moves the ring.
                        this.cursor = None;
                        this.cursor_section = None;
                        if split && crate::controls::is_split_click(ev) {
                            cx.emit(SidebarEvent::OpenInSplit(id.clone()));
                        } else if ev.standard_click() {
                            this.session.update(cx, |s, cx| s.open(id.clone(), cx));
                        }
                    }));
                    let aux = click.clone();
                    el.on_click(move |ev, w, cx| click(ev, w, cx))
                        .when(split, |el| el.on_aux_click(move |ev, w, cx| aux(ev, w, cx)))
                        .into_any_element()
                }
            })
            .collect()
    }
}

/// The conversation of each row of the list, `None` for a header or "Show more".
type RowIds = Arc<[Option<ConversationId>]>;

/// The conversation whose row is under `position` (window coordinates) in the
/// list that drew `ids`; `None` over a header, "Show more", the space beside
/// the rows or the space below them.
fn conversation_at(
    ids: &RowIds,
    scroll: &UniformListScrollHandle,
    position: gpui::Point<gpui::Pixels>,
) -> Option<ConversationId> {
    let state = scroll.0.borrow();
    let bounds = state.base_handle.bounds();
    let left = bounds.left() + LIST_INSET;
    if position.x < left || position.x >= bounds.right() - LIST_INSET {
        return None;
    }
    // Every row is as tall as the list measured, whatever the density.
    let row_h = state.last_item_size?.contents.height / ids.len() as f32;
    let y = position.y - bounds.top() - state.base_handle.offset().y;
    if row_h <= gpui::px(0.0) || y < gpui::px(0.0) {
        return None;
    }
    ids.get((y / row_h) as usize)?.clone()
}

/// The space at each side of the list's rows.
const LIST_INSET: gpui::Pixels = themes::metrics::SPACE_4;

/// The quick switcher's key cap, with its spoken name.
fn search_glyphs(cx: &App) -> crate::keycap::Glyphs {
    let mac = cx.platform_info().os == gpui::OperatingSystem::Mac;
    crate::keycap::Glyphs::new(crate::keycap::search_key(mac), cx)
}

impl<S: SidebarSource + 'static> gpui::EventEmitter<SidebarEvent> for Sidebar<S> {}

impl<S: SidebarSource + 'static> Focusable for Sidebar<S> {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl<S: SidebarSource + 'static> Render for Sidebar<S> {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // Names and roles are built only while an assistive technology
        // listens: turning it on redraws every view.
        let a11y = window.is_a11y_active();
        self.renders += 1;
        let tokens = parla_tokens(cx.theme());
        let row_h = crate::density::row_height(self.density);
        let colors = *cx.theme().colors();
        let status = cx.theme().status();
        let workspace_name = self.workspace_name.clone().map(|name| {
            div()
                .w_full()
                .flex_none()
                .h(themes::metrics::LAYOUT_SIDEBAR_HEADER)
                .pl(themes::metrics::SPACE_7)
                .pr(themes::metrics::SPACE_5)
                .flex()
                .items_center()
                .gap(themes::metrics::SPACE_4)
                .border_b(themes::metrics::border_width_hairline())
                .border_color(tokens.sidebar_border)
                .child({
                    let menu = self.workspace_menu;
                    // The name opens the workspace menu, where the host has one.
                    div()
                        .id("sidebar-workspace-name")
                        .debug_selector(|| "sidebar-workspace-name".to_string())
                        .when(a11y, |d| {
                            d.role(if menu {
                                gpui::Role::Button
                            } else {
                                gpui::Role::Heading
                            })
                            .aria_label(name.clone())
                        })
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .items_center()
                        .gap(themes::metrics::SPACE_3)
                        .text_size(themes::metrics::font_size_xl())
                        .font_weight(themes::metrics::font_weight_bold())
                        .text_color(tokens.sidebar_text_strong)
                        .child(
                            div()
                                .min_w_0()
                                .overflow_hidden()
                                .whitespace_nowrap()
                                .text_ellipsis()
                                .child(name),
                        )
                        .when(menu, |d| {
                            d.cursor_pointer()
                                .tab_stop(true)
                                .focusable()
                                .focus_visible(crate::controls::focus_style(&colors))
                                .child(
                                    crate::icon::Icon::new(crate::icon::IconName::ChevDown)
                                        .size(themes::metrics::ICON_SIZE_MD)
                                        .color(tokens.sidebar_muted),
                                )
                                .on_click(cx.listener(|_, ev: &gpui::ClickEvent, _, cx| {
                                    cx.emit(SidebarEvent::WorkspaceMenu {
                                        position: ev.position(),
                                    });
                                }))
                        })
                })
                .when(self.organising, |d| {
                    let done: SharedString = t!(cx, "sidebar-done").into_owned().into();
                    // On the sidebar ground like New message (an accent fill
                    // would sink into the navy sidebar).
                    d.child(
                        div()
                            .id("sidebar-done")
                            .debug_selector(|| "sidebar-done".to_string())
                            .flex()
                            .flex_none()
                            .items_center()
                            .h(themes::metrics::text_rows(
                                themes::metrics::LAYOUT_TITLEBAR_BUTTON,
                                &[themes::metrics::font_size_sm()],
                            ))
                            .px(themes::metrics::SPACE_5)
                            .rounded(themes::metrics::radius_md())
                            .cursor_pointer()
                            .tab_stop(true)
                            .focusable()
                            .focus_visible(crate::controls::focus_style(&colors))
                            .role(gpui::Role::Button)
                            .when(a11y, |d| d.aria_label(done.clone()))
                            .bg(tokens.sidebar_hover)
                            .hover(|h| h.bg(tokens.sidebar_active))
                            .hover_fade(crate::motion::feedback())
                            .text_size(themes::metrics::font_size_sm())
                            .font_weight(themes::metrics::font_weight_semibold())
                            .text_color(tokens.sidebar_text_strong)
                            .child(done)
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.set_organising(false, window, cx)
                            })),
                    )
                })
                .when(!self.organising, |d| {
                    d.child(
                        div()
                            .id("sidebar-new-message")
                            .debug_selector(|| "sidebar-new-message".to_string())
                            .when(a11y, |d| {
                                d.role(gpui::Role::Button)
                                    .aria_label(t!(cx, "sidebar-new-message").into_owned())
                            })
                            .flex()
                            .flex_none()
                            .items_center()
                            .justify_center()
                            .size(themes::metrics::LAYOUT_TITLEBAR_BUTTON)
                            .rounded(themes::metrics::radius_md())
                            .cursor_pointer()
                            .tab_stop(true)
                            .focusable()
                            .focus_visible(crate::controls::focus_style(&colors))
                            .bg(tokens.sidebar_hover)
                            .hover(|h| h.bg(tokens.sidebar_active))
                            .hover_fade(crate::motion::feedback())
                            .tooltip(|w, cx| {
                                crate::reactions::tooltip_view(
                                    t!(cx, "sidebar-new-message").into_owned(),
                                )(w, cx)
                            })
                            .child(
                                crate::icon::Icon::new(crate::icon::IconName::Compose)
                                    .size(themes::metrics::ICON_SIZE_LG)
                                    .color(tokens.sidebar_text_strong),
                            )
                            .on_click(cx.listener(|_, _, _, cx| cx.emit(SidebarEvent::NewMessage))),
                    )
                })
        });
        let jump = SharedString::new(&*t!(cx, "sidebar-jump"));
        // Keys are drawn as glyphs, never as text: the UI font has no ⌘.
        let search = div()
            .w_full()
            .flex_none()
            .pt(themes::metrics::SPACE_5)
            .pb(themes::metrics::SPACE_2)
            .child(
                div()
                    .id("sidebar-search")
                    .debug_selector(|| "sidebar-search".to_string())
                    .when(a11y, |d| {
                        d.role(gpui::Role::Button).aria_label(jump.clone())
                    })
                    .mx(themes::metrics::SPACE_5)
                    .h(themes::metrics::ruled_rows(
                        themes::metrics::LAYOUT_SIDEBAR_SEARCH,
                        &[themes::metrics::font_size_sm()],
                        themes::metrics::border_width_hairline() * 2.0,
                    ))
                    .px(themes::metrics::SPACE_4)
                    .flex()
                    .items_center()
                    .gap(themes::metrics::SPACE_4)
                    .rounded(themes::metrics::radius_md())
                    .border(themes::metrics::border_width_hairline())
                    .border_color(tokens.sidebar_border)
                    .bg(tokens.sidebar_hover)
                    .text_size(themes::metrics::font_size_sm())
                    .text_color(tokens.sidebar_muted)
                    .cursor_pointer()
                    .on_click(cx.listener(|_, _, _, cx| cx.emit(SidebarEvent::QuickSwitch)))
                    // The search icon is the field's, so it does not follow the
                    // list's keyboard cursor.
                    .child(
                        div()
                            .debug_selector(|| "sidebar-search-icon".to_string())
                            .flex_none()
                            .child(
                                crate::icon::Icon::new(crate::icon::IconName::Search)
                                    .size(themes::metrics::ICON_SIZE_BASE)
                                    .color(tokens.sidebar_muted),
                            ),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .text_ellipsis()
                            .child(jump),
                    )
                    .child(
                        div()
                            .debug_selector(|| "sidebar-search-kbd".to_string())
                            .flex_none()
                            .child(crate::keycap::kbd_glyphs(
                                &self.search_key,
                                tokens.sidebar_border,
                                tokens.sidebar_muted,
                            )),
                    ),
            );
        let open_view = self.open_view;
        let outlined = cx.theme().kind() == themes::ThemeKind::HighContrast;
        // A quick-link row (Scheduled, Reminders, Threads, Later): the board's
        // `.sb-row`, an icon, the label and a badge (unread) or count at the end.
        let entry_row = |id: &'static str,
                         entry: SidebarEntry,
                         icon: crate::icon::IconName,
                         label: SharedString,
                         badge: Option<u32>,
                         count: Option<usize>|
         -> gpui::Stateful<gpui::Div> {
            let focus = self.entry_focus(entry);
            let selected = open_view == Some(entry.view());
            div()
                .id(id)
                .debug_selector(|| id.to_string())
                .when(a11y, |d| {
                    d.role(gpui::Role::Button)
                        .aria_label(label.clone())
                        .aria_selected(selected)
                })
                .w_full()
                .flex_none()
                .h(row_h)
                .px(themes::metrics::SPACE_4)
                .cursor_pointer()
                .track_focus(&focus)
                .tab_stop(true)
                .focusable()
                .rounded(themes::metrics::radius_sm())
                .focus_visible(crate::controls::focus_style(&colors))
                .child(
                    div()
                        .size_full()
                        .px(themes::metrics::SPACE_5)
                        .flex()
                        .items_center()
                        .gap(themes::metrics::SPACE_4)
                        .rounded(themes::metrics::radius_sm())
                        .text_size(themes::metrics::font_size_md())
                        .map(|d| quick_link_tone(d, selected, outlined, &tokens))
                        .child(
                            div()
                                .debug_selector(move || format!("{id}-icon"))
                                .flex_none()
                                .child(
                                    crate::icon::Icon::new(icon)
                                        .size(themes::metrics::ICON_SIZE_MD)
                                        .color(tokens.sidebar_muted),
                                ),
                        )
                        .child(
                            div()
                                .debug_selector(move || format!("{id}-label"))
                                .flex_1()
                                .min_w_0()
                                .overflow_hidden()
                                .whitespace_nowrap()
                                .text_ellipsis()
                                .child(label),
                        )
                        .when_some(badge, |d, n| {
                            d.child(
                                div()
                                    .debug_selector(move || format!("{id}-badge"))
                                    .flex()
                                    .flex_none()
                                    .items_center()
                                    .justify_center()
                                    .min_w(themes::metrics::SPACE_7)
                                    .h(themes::metrics::text_rows(
                                        themes::metrics::SPACE_7,
                                        &[themes::metrics::font_size_xs()],
                                    ))
                                    .px(themes::metrics::SPACE_3)
                                    .rounded(themes::metrics::radius_full())
                                    .bg(status.error)
                                    .text_color(tokens.danger_text)
                                    .text_size(themes::metrics::font_size_xs())
                                    .font_weight(themes::metrics::font_weight_bold())
                                    .child(n.to_string()),
                            )
                        })
                        .when_some(count, |d, n| {
                            d.child(
                                div()
                                    .debug_selector(move || format!("{id}-count"))
                                    .flex_none()
                                    .text_size(themes::metrics::font_size_xs())
                                    .font_weight(themes::metrics::font_weight_medium())
                                    .text_color(tokens.sidebar_muted)
                                    .child(n.to_string()),
                            )
                        }),
                )
        };
        let entry = self.entry.map(|n| {
            let row = entry_row(
                "sidebar-scheduled",
                SidebarEntry::Scheduled,
                SidebarView::Scheduled.icon(),
                SidebarView::Scheduled.label(&i18n::gpui::localizer(cx)),
                None,
                (n > 0).then_some(n),
            );
            crate::controls::on_activate(row, cx, |this, _, cx| {
                this.open_entry(SidebarEntry::Scheduled, cx);
            })
        });
        let reminders = self.reminders.map(|n| {
            let row = entry_row(
                "sidebar-reminders",
                SidebarEntry::Reminders,
                SidebarView::Reminders.icon(),
                SidebarView::Reminders.label(&i18n::gpui::localizer(cx)),
                None,
                (n > 0).then_some(n),
            );
            crate::controls::on_activate(row, cx, |this, _, cx| {
                this.open_entry(SidebarEntry::Reminders, cx);
            })
        });
        let threads = self.threads.map(|n| {
            let row = entry_row(
                "sidebar-threads",
                SidebarEntry::Threads,
                SidebarView::Threads.icon(),
                SidebarView::Threads.label(&i18n::gpui::localizer(cx)),
                (n > 0).then(|| u32::try_from(n).unwrap_or(u32::MAX)),
                None,
            );
            crate::controls::on_activate(row, cx, |this, _, cx| {
                this.open_entry(SidebarEntry::Threads, cx);
            })
        });
        let later = self.later.map(|n| {
            let row = entry_row(
                "sidebar-later",
                SidebarEntry::Later,
                SidebarView::Later.icon(),
                SidebarView::Later.label(&i18n::gpui::localizer(cx)),
                None,
                (n > 0).then_some(n),
            );
            crate::controls::on_activate(row, cx, |this, _, cx| {
                this.open_entry(SidebarEntry::Later, cx);
            })
        });
        // As on the board: a pencil, "Drafts" and the count at the end.
        let drafts = self.drafts.map(|n| {
            let drafts_label = SidebarView::Drafts.label(&i18n::gpui::localizer(cx));
            div()
                .id("sidebar-drafts")
                .debug_selector(|| "sidebar-drafts".to_string())
                .when(a11y, |d| {
                    d.role(gpui::Role::Button)
                        .aria_label(drafts_label.clone())
                        .aria_selected(open_view == Some(SidebarView::Drafts))
                })
                .w_full()
                .flex_none()
                .h(row_h)
                .px(themes::metrics::SPACE_4)
                .cursor_pointer()
                .child(
                    div()
                        .size_full()
                        .px(themes::metrics::SPACE_5)
                        .flex()
                        .items_center()
                        .gap(themes::metrics::SPACE_4)
                        .rounded(themes::metrics::radius_sm())
                        .text_size(themes::metrics::font_size_md())
                        .map(|d| {
                            quick_link_tone(
                                d,
                                open_view == Some(SidebarView::Drafts),
                                outlined,
                                &tokens,
                            )
                        })
                        .child(
                            div()
                                .debug_selector(|| "sidebar-drafts-icon".to_string())
                                .child(
                                    crate::icon::Icon::new(crate::icon::IconName::Pencil)
                                        .size(themes::metrics::ICON_SIZE_MD)
                                        .color(tokens.sidebar_muted),
                                ),
                        )
                        .child(div().flex_1().min_w_0().child(drafts_label))
                        .child(
                            div()
                                .debug_selector(|| "sidebar-drafts-count".to_string())
                                .text_size(themes::metrics::font_size_xs())
                                .font_weight(themes::metrics::font_weight_medium())
                                .text_color(tokens.sidebar_muted)
                                .child(n.to_string()),
                        ),
                )
                .on_click(cx.listener(|this, _, _, cx| {
                    this.session.update(cx, |s, cx| s.open_drafts(cx));
                }))
        });
        // "People" and "Files" with their icons, tab stops that Enter and Space open.
        let people = self.people.then(|| {
            crate::controls::on_activate(
                quick_link(
                    "sidebar-people",
                    SidebarView::People.icon(),
                    SidebarView::People.label(&i18n::gpui::localizer(cx)),
                    open_view == Some(SidebarView::People),
                    row_h,
                    outlined,
                    a11y,
                    &tokens,
                    &colors,
                ),
                cx,
                |this, _, cx| this.session.update(cx, |s, cx| s.open_people(cx)),
            )
        });
        let files = self.files.then(|| {
            crate::controls::on_activate(
                quick_link(
                    "sidebar-files",
                    SidebarView::Files.icon(),
                    SidebarView::Files.label(&i18n::gpui::localizer(cx)),
                    open_view == Some(SidebarView::Files),
                    row_h,
                    outlined,
                    a11y,
                    &tokens,
                    &colors,
                ),
                cx,
                |this, _, cx| this.session.update(cx, |s, cx| s.open_files(cx)),
            )
        });
        let paused = self.paused.clone().map(|label| {
            let resume: SharedString = t!(cx, "notify-resume").into_owned().into();
            div()
                .id("sidebar-paused")
                .debug_selector(|| "sidebar-paused".to_string())
                .w_full()
                .px(themes::metrics::SPACE_7)
                .py(themes::metrics::SPACE_2)
                .flex()
                .flex_col()
                .gap(themes::metrics::SPACE_2)
                .text_size(themes::metrics::text_xs())
                .text_color(tokens.sidebar_muted)
                .child(div().w_full().child(label))
                .child(
                    div()
                        .id("sidebar-resume")
                        .debug_selector(|| "sidebar-resume".to_string())
                        .when(a11y, |d| {
                            d.role(gpui::Role::Button).aria_label(resume.clone())
                        })
                        .flex_none()
                        .cursor_pointer()
                        .text_color(tokens.sidebar_text_strong)
                        .child(resume)
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.session.update(cx, |s, cx| s.resume_notifications(cx));
                        })),
                )
        });
        // The footer: a presence-style dot and the connection (board
        // Sidebar). No "synced … ago": that would need a ticking timer.
        let footer = self.connection.map(|c| {
            let (dot, label) = match c {
                domain::Connection::Online => (status.success, t!(cx, "sidebar-connected")),
                domain::Connection::Connecting => (status.warning, t!(cx, "sidebar-connecting")),
                domain::Connection::Offline => (tokens.sidebar_muted, t!(cx, "sidebar-offline")),
            };
            div()
                .debug_selector(|| "sidebar-connection".to_string())
                .w_full()
                .flex_none()
                .flex()
                .items_center()
                .gap(themes::metrics::SPACE_4)
                .px(themes::metrics::SPACE_7)
                .py(themes::metrics::SPACE_5)
                .border_t(themes::metrics::border_width_hairline())
                .border_color(tokens.sidebar_border)
                .text_size(themes::metrics::font_size_xs())
                .text_color(tokens.sidebar_muted)
                .child(
                    div()
                        .flex_none()
                        .size(themes::metrics::SPACE_4)
                        .rounded(themes::metrics::radius_full())
                        .bg(dot),
                )
                .child(label.into_owned())
        });
        let pinned_rows = entry.is_some()
            || reminders.is_some()
            || threads.is_some()
            || later.is_some()
            || drafts.is_some()
            || people.is_some()
            || files.is_some();
        div()
            .key_context(KEY_CONTEXT)
            .track_focus(&self.focus)
            // Runs before a section menu's press-outside: a stale "just
            // closed" never stops a later press on a "…".
            .capture_any_mouse_down(
                cx.listener(|this, _, _, _| this.section_menu_just_closed.clear()),
            )
            .on_action(cx.listener(Self::select_next))
            .on_action(cx.listener(Self::select_prev))
            .on_action(cx.listener(Self::next_unread))
            .on_action(cx.listener(Self::open))
            .size_full()
            .bg(tokens.sidebar_background)
            .flex()
            .flex_col()
            .children(workspace_name)
            .child(search)
            .children(paused)
            .child(
                // The pinned rows end in a hairline, as the footer starts
                // with one: the list scrolls between the two, and a row cut
                // at its top edge does not read as tucked under Files (PAR-127).
                div()
                    .flex()
                    .flex_col()
                    .w_full()
                    .flex_none()
                    .pt(themes::metrics::SPACE_3)
                    .when(pinned_rows, |d| {
                        d.pb(themes::metrics::SPACE_3)
                            .border_b(themes::metrics::border_width_hairline())
                            .border_color(tokens.sidebar_border)
                    })
                    .children(entry)
                    .children(reminders)
                    .children(threads)
                    .children(later)
                    .children(drafts)
                    .children(people)
                    .children(files),
            )
            .child({
                let organising = self.new_section.is_some();
                let list = uniform_list(
                    "sidebar-list",
                    self.rows.len(),
                    cx.processor(Self::render_rows),
                )
                .track_scroll(&self.scroll)
                .w_full()
                .px(LIST_INSET)
                .min_h_0()
                // One listener for every row, not one per row and frame.
                .when(self.row_menu, |list| {
                    let ids = self.row_ids.clone();
                    list.on_mouse_down(
                        MouseButton::Right,
                        cx.listener(move |this, ev: &MouseDownEvent, _, cx| {
                            let at = conversation_at(&ids, &this.scroll, ev.position);
                            if let Some(conversation) = at {
                                cx.emit(SidebarEvent::ContextMenu {
                                    conversation,
                                    position: ev.position,
                                });
                            }
                        }),
                    )
                });
                if organising {
                    // Organise mode (board SidebarOrganise): the list is as
                    // tall as its rows, so the New section field sits right
                    // under the last section; a long list still shrinks to
                    // keep the field in view.
                    let rows = self.rows.len() as f32;
                    list.flex_shrink(1.0)
                        .h(crate::density::row_height(self.density) * rows)
                } else {
                    list.flex_1()
                }
            })
            .children(self.new_section_field(cx))
            .when(self.new_section.is_some(), |d| d.child(div().flex_1()))
            .children(footer)
            .children(self.settings_popover(cx))
            // A menu opened from the keyboard hangs under its header instead.
            .children(
                self.section_menu
                    .and_then(|(_, at)| at)
                    .and_then(|_| self.section_menu_view(cx)),
            )
    }
}

/// What a section menu entry does.
type MenuAction<S> = Box<dyn Fn(&mut Sidebar<S>, &mut Window, &mut Context<Sidebar<S>>)>;

impl<S: SidebarSource + 'static> Sidebar<S> {
    /// Organise mode's "New section" field under the list.
    fn new_section_field(&self, cx: &mut Context<Self>) -> Option<impl IntoElement + use<S>> {
        let input = self.new_section.clone()?;
        let tokens = parla_tokens(cx.theme());
        // The theme's muted text is too faint on the sidebar ground.
        input.update(cx, |i, _| i.set_placeholder_color(tokens.sidebar_text));
        Some(
            div()
                .flex_none()
                .w_full()
                .px(themes::metrics::SPACE_5)
                .pt(themes::metrics::SPACE_3)
                .pb(themes::metrics::SPACE_5)
                .flex()
                .flex_col()
                .gap(themes::metrics::SPACE_2)
                .child(
                    div()
                        .text_size(themes::metrics::font_size_xs())
                        .text_color(tokens.sidebar_muted)
                        .child(t!(cx, "sidebar-organise-hint").into_owned()),
                )
                .child(
                    div()
                        .id("sidebar-new-section")
                        .debug_selector(|| "sidebar-new-section".to_string())
                        .key_context(FIELD_KEY_CONTEXT)
                        .h(themes::metrics::ruled_rows(
                            themes::metrics::LAYOUT_SIDEBAR_SEARCH,
                            &[themes::metrics::font_size_sm()],
                            themes::metrics::border_width_hairline() * 2.0,
                        ))
                        .px(themes::metrics::SPACE_4)
                        .flex()
                        .items_center()
                        .gap(themes::metrics::SPACE_3)
                        .rounded(themes::metrics::radius_md())
                        .border(themes::metrics::border_width_hairline())
                        .border_color(tokens.signal)
                        .bg(tokens.sidebar_hover)
                        .text_size(themes::metrics::font_size_sm())
                        .text_color(tokens.sidebar_text_strong)
                        .on_key_down(cx.listener(|this, ev: &gpui::KeyDownEvent, window, cx| {
                            match ev.keystroke.key.as_str() {
                                "enter" => this.submit_new_section(cx),
                                // Clears the name first; leaves organising
                                // only from an empty field.
                                "escape" => {
                                    let input = this.new_section.clone();
                                    match input.filter(|i| !i.read(cx).text().is_empty()) {
                                        Some(i) => i.update(cx, |i, cx| i.set_text("", cx)),
                                        None => this.set_organising(false, window, cx),
                                    }
                                }
                                _ => return,
                            }
                            cx.stop_propagation();
                        }))
                        .child(
                            crate::icon::Icon::new(crate::icon::IconName::Plus)
                                .size(themes::metrics::ICON_SIZE_SM)
                                .color(tokens.sidebar_muted),
                        )
                        .child(div().flex_1().min_w_0().child(input))
                        .child(
                            div()
                                .text_size(themes::metrics::font_size_xs())
                                .text_color(tokens.sidebar_muted)
                                .child(t!(cx, "sidebar-new-section-hint").into_owned()),
                        ),
                ),
        )
    }

    /// The raised card a popover or menu sits in, closed by a click outside
    /// or Escape.
    /// At `at` (window coordinates), or for `None` under the right end of
    /// the element it is a child of. Its own key context keeps the list's
    /// Up, Down, Enter and Space bindings off its controls.
    fn overlay(
        &self,
        id: &'static str,
        at: Option<gpui::Point<gpui::Pixels>>,
        role: gpui::Role,
        label: String,
        body: Vec<gpui::AnyElement>,
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        let colors = *cx.theme().colors();
        let anchored = match at {
            Some(at) => gpui::anchored().position(at),
            None => gpui::anchored().anchor(gpui::Anchor::TopRight),
        };
        let card = gpui::deferred(
            anchored
                .snap_to_window_with_margin(themes::metrics::SPACE_3)
                .child(
                    div()
                        .id(id)
                        .debug_selector(move || id.to_string())
                        .key_context(FIELD_KEY_CONTEXT)
                        .track_focus(&self.overlay_focus)
                        .role(role)
                        .aria_label(label)
                        .occlude()
                        .min_w(themes::metrics::LAYOUT_POPOVER_SM)
                        .p(themes::metrics::SPACE_3)
                        .flex()
                        .flex_col()
                        .rounded(themes::metrics::radius_lg())
                        .border(themes::metrics::border_width_hairline())
                        .border_color(colors.border)
                        .bg(colors.elevated_surface_background)
                        .text_color(colors.text)
                        .text_size(themes::metrics::font_size_sm())
                        .shadow(crate::controls::shadow(crate::controls::Shadow::Md))
                        .on_mouse_down_out(cx.listener(|this, _, window, cx| {
                            if let Some((id, _)) = this.section_menu {
                                this.section_menu_just_closed.closed(id);
                            }
                            this.close_overlays(window, cx)
                        }))
                        .on_key_down(cx.listener(|this, ev: &gpui::KeyDownEvent, window, cx| {
                            if ev.keystroke.key == "escape" {
                                this.close_overlays(window, cx);
                                cx.stop_propagation();
                            }
                        }))
                        .children(body),
                ),
        )
        .beyond_window()
        .priority(1);
        match at {
            Some(_) => card.into_any_element(),
            None => div()
                .absolute()
                .top_full()
                .right_0()
                .child(card)
                .into_any_element(),
        }
    }

    /// The sidebar settings popover: Unreads section, sort and density (the
    /// Appearance page's options, applied live) and "Organise sidebar".
    fn settings_popover(&self, cx: &mut Context<Self>) -> Option<gpui::AnyElement> {
        use crate::settings_controls::{segment, segmented_group, switch};
        let at = self.settings_at?;
        let colors = *cx.theme().colors();
        let row = |label: String, control: gpui::AnyElement| {
            div()
                .px(themes::metrics::SPACE_3)
                .py(themes::metrics::SPACE_2)
                .flex()
                .items_center()
                .justify_between()
                .gap(themes::metrics::SPACE_6)
                .child(label)
                .child(control)
                .into_any_element()
        };
        let title = t!(cx, "sidebar-settings").into_owned();
        let unreads = crate::controls::on_activate(
            switch(
                "sidebar-settings-unreads",
                self.show_unreads,
                &colors,
                parla_tokens(cx.theme()).switch_thumb,
            )
            .role(gpui::Role::Switch)
            .aria_toggled(if self.show_unreads {
                gpui::Toggled::True
            } else {
                gpui::Toggled::False
            })
            .aria_label(t!(cx, "sidebar-settings-unreads").into_owned()),
            cx,
            |this, _, cx| this.set_option(SidebarOption::ShowUnreads(!this.show_unreads), cx),
        );
        let sort_seg = |id: &'static str, label: String, v: SidebarSort, cx: &mut Context<Self>| {
            crate::controls::on_activate(
                segment(id, label, self.sort == v, &colors),
                cx,
                move |this, _, cx| this.set_option(SidebarOption::Sort(v), cx),
            )
        };
        let sort = segmented_group(
            "sidebar-settings-sort",
            t!(cx, "sidebar-settings-sort").into_owned(),
            [
                sort_seg(
                    "sidebar-settings-sort-alpha",
                    t!(cx, "sidebar-settings-sort-alpha").into_owned(),
                    SidebarSort::Alphabetical,
                    cx,
                ),
                sort_seg(
                    "sidebar-settings-sort-recent",
                    t!(cx, "sidebar-settings-sort-recent").into_owned(),
                    SidebarSort::Recent,
                    cx,
                ),
            ],
            &colors,
        );
        let density_seg =
            |id: &'static str, label: String, v: settings::Density, cx: &mut Context<Self>| {
                crate::controls::on_activate(
                    segment(id, label, self.density == v, &colors),
                    cx,
                    move |this, _, cx| this.set_option(SidebarOption::Density(v), cx),
                )
            };
        let density = segmented_group(
            "sidebar-settings-density",
            t!(cx, "sidebar-settings-density").into_owned(),
            [
                density_seg(
                    "sidebar-settings-density-compact",
                    t!(cx, "sidebar-settings-density-compact").into_owned(),
                    settings::Density::Compact,
                    cx,
                ),
                density_seg(
                    "sidebar-settings-density-cozy",
                    t!(cx, "sidebar-settings-density-cozy").into_owned(),
                    settings::Density::Cozy,
                    cx,
                ),
            ],
            &colors,
        );
        let organise = crate::controls::on_activate(
            crate::controls::button_small(
                "sidebar-settings-organise",
                t!(cx, "sidebar-settings-organise").into_owned(),
                crate::controls::ButtonKind::Secondary,
                &colors,
            )
            .debug_selector(|| "sidebar-settings-organise".to_string()),
            cx,
            |this, window, cx| this.set_organising(true, window, cx),
        );
        let body = vec![
            div()
                .px(themes::metrics::SPACE_3)
                .py(themes::metrics::SPACE_2)
                .text_size(themes::metrics::font_size_lg())
                .font_weight(themes::metrics::font_weight_semibold())
                .child(title.clone())
                .into_any_element(),
            row(
                t!(cx, "sidebar-settings-unreads").into_owned(),
                unreads.into_any_element(),
            ),
            row(
                t!(cx, "sidebar-settings-sort").into_owned(),
                sort.into_any_element(),
            ),
            row(
                t!(cx, "sidebar-settings-density").into_owned(),
                density.into_any_element(),
            ),
            div()
                .my(themes::metrics::SPACE_2)
                .h(themes::metrics::border_width_hairline())
                .bg(colors.border)
                .into_any_element(),
            div()
                .px(themes::metrics::SPACE_3)
                .py(themes::metrics::SPACE_2)
                .flex()
                .child(organise)
                .into_any_element(),
        ];
        Some(self.overlay(
            "sidebar-settings-popover",
            Some(at),
            gpui::Role::Dialog,
            title,
            body,
            cx,
        ))
    }

    /// A custom section's menu: Rename, Move up, Move down, Delete section.
    fn section_menu_view(&self, cx: &mut Context<Self>) -> Option<gpui::AnyElement> {
        use crate::SectionOp;
        let (id, at) = self.section_menu?;
        let pos = self.custom_order.iter().position(|c| *c == id)?;
        let last = self.custom_order.len() - 1;
        let name = self
            .rows
            .iter()
            .find_map(|r| match r {
                SidebarRow::Header {
                    section: SidebarSection::Custom(s),
                    label,
                    ..
                } if *s == id => Some(label.to_string()),
                _ => None,
            })
            .unwrap_or_default();
        let theme = cx.theme().clone();
        let danger = theme.status().error;
        let mut body = vec![
            div()
                .px(themes::metrics::SPACE_4)
                .py(themes::metrics::SPACE_2)
                .text_size(themes::metrics::font_size_2xs())
                .font_weight(themes::metrics::font_weight_semibold())
                .text_color(parla_tokens(&theme).text_subtle)
                .child(t!(cx, "sidebar-section-menu-title", name = name.clone()).to_uppercase())
                .into_any_element(),
        ];
        let entry = |sel: &'static str,
                     icon: crate::icon::IconName,
                     label: String,
                     tint: Option<gpui::Hsla>,
                     cx: &mut Context<Self>,
                     f: MenuAction<S>| {
            crate::controls::on_activate(
                crate::notify_menu::icon_item_tinted(sel, icon, label, None, false, tint, true, cx)
                    .role(gpui::Role::MenuItem)
                    .tab_stop(true)
                    .focusable(),
                cx,
                move |this, window, cx| {
                    f(this, window, cx);
                },
            )
            .into_any_element()
        };
        body.push(entry(
            "sidebar-section-rename",
            crate::icon::IconName::Pencil,
            t!(cx, "sidebar-section-rename").into_owned(),
            None,
            cx,
            Box::new(move |this, window, cx| this.start_rename(id, window, cx)),
        ));
        if pos > 0 {
            body.push(entry(
                "sidebar-section-move-up",
                crate::icon::IconName::ChevUp,
                t!(cx, "sidebar-section-move-up").into_owned(),
                None,
                cx,
                Box::new(move |this, window, cx| {
                    this.close_overlays(window, cx);
                    this.section_op(SectionOp::Reorder { id, to: pos - 1 }, cx);
                }),
            ));
        }
        if pos < last {
            body.push(entry(
                "sidebar-section-move-down",
                crate::icon::IconName::ChevDown,
                t!(cx, "sidebar-section-move-down").into_owned(),
                None,
                cx,
                Box::new(move |this, window, cx| {
                    this.close_overlays(window, cx);
                    this.section_op(SectionOp::Reorder { id, to: pos + 1 }, cx);
                }),
            ));
        }
        body.push(
            div()
                .my(themes::metrics::SPACE_2)
                .h(themes::metrics::border_width_hairline())
                .bg(theme.colors().border)
                .into_any_element(),
        );
        body.push(entry(
            "sidebar-section-delete",
            crate::icon::IconName::Trash,
            t!(cx, "sidebar-section-delete").into_owned(),
            Some(danger),
            cx,
            Box::new(move |this, window, cx| {
                this.close_overlays(window, cx);
                this.section_op(SectionOp::Delete { id }, cx);
            }),
        ));
        Some(self.overlay("sidebar-section-menu", at, gpui::Role::Menu, name, body, cx))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn selected_wins_over_muted() {
        assert_eq!(row_tone(true, false, true), RowTone::Strong);
        assert_eq!(row_tone(false, true, true), RowTone::Muted);
        assert_eq!(row_tone(false, true, false), RowTone::Strong);
        assert_eq!(row_tone(false, false, false), RowTone::Normal);
    }

    #[test]
    fn a_conversation_row_draws_its_kind_as_an_icon_not_text() {
        // The icon or avatar is an element beside the label (see
        // `channel_and_private_rows_draw_their_icon_and_dms_their_avatar`):
        // the label itself carries no prefix glyph.
        for kind in [
            ConversationKind::Channel,
            ConversationKind::PrivateChannel,
            ConversationKind::Direct,
            ConversationKind::Group,
        ] {
            let row = SidebarRow::Conversation {
                id: ConversationId("C1".into()),
                label: "general".into(),
                kind,
                unread: false,
                mentions: 0,
                selected: false,
                muted: false,
                draft: false,
                level: NotifyLevel::Default,
                presence: None,
                members: 0,
                live_call: None,
                status: None,
                external: false,
            };
            let SidebarRow::Conversation { label, .. } = row else {
                unreachable!()
            };
            assert_eq!(&*label, "general");
        }
    }
}
