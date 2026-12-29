//! The sidebar for the phone apps: the core's `domain::sidebar::sections`
//! turned into records the apps draw as they are. Every rule (sections, order,
//! collapse, the direct-messages cap, labels, mute, presence) is the core's;
//! the text is localised here, so Swift and Kotlin keep none of it.

use std::collections::BTreeSet;

use domain::sidebar::{
    self as core, MemberIndex, Presence, SectionKey, SidebarQuery, SidebarSection,
};
use domain::{ConversationId, ConversationKind, NotifyLevel, WorkspaceState};
use settings::SidebarSettings;

/// A section the user can fold, by its key.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum SidebarSectionKey {
    Starred,
    Unreads,
    /// One of the user's own sections, by its id.
    Custom {
        id: u32,
    },
    Channels,
    DirectMessages,
}

impl From<SidebarSectionKey> for SectionKey {
    fn from(k: SidebarSectionKey) -> Self {
        match k {
            SidebarSectionKey::Starred => SectionKey::Starred,
            SidebarSectionKey::Unreads => SectionKey::Unreads,
            SidebarSectionKey::Custom { id } => SectionKey::Custom(id),
            SidebarSectionKey::Channels => SectionKey::Channels,
            SidebarSectionKey::DirectMessages => SectionKey::DirectMessages,
        }
    }
}

impl From<SectionKey> for SidebarSectionKey {
    fn from(k: SectionKey) -> Self {
        match k {
            SectionKey::Starred => SidebarSectionKey::Starred,
            SectionKey::Unreads => SidebarSectionKey::Unreads,
            SectionKey::Custom(id) => SidebarSectionKey::Custom { id },
            SectionKey::Channels => SidebarSectionKey::Channels,
            SectionKey::DirectMessages => SidebarSectionKey::DirectMessages,
        }
    }
}

/// What the app asks the sidebar to list. The app keeps these few view
/// choices; the core decides everything else.
#[derive(Debug, Clone, Default, PartialEq, Eq, uniffi::Record)]
pub struct SidebarRequest {
    /// The conversation on screen.
    #[uniffi(default = None)]
    pub selected: Option<String>,
    /// The conversation that was unread when opened: it stays in "Unreads"
    /// while it stays open.
    #[uniffi(default = None)]
    pub pinned: Option<String>,
    /// "Direct messages" lists every row instead of the most recent ones.
    #[uniffi(default = false)]
    pub dms_expanded: bool,
    /// The sections the user folded.
    #[uniffi(default = [])]
    pub collapsed: Vec<SidebarSectionKey>,
    /// Unix seconds "now" for status expiry. `None` reads the system clock.
    #[uniffi(default = None)]
    pub now: Option<i64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum SidebarKind {
    Channel,
    PrivateChannel,
    Direct,
    Group,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum SidebarLevel {
    Default,
    All,
    Mentions,
    Nothing,
}

/// A person's presence as far as it is known.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum SidebarPresence {
    Active,
    Away,
}

/// One conversation row, ready to draw.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct SidebarRowView {
    /// Unique within one `SidebarView`: the section plus the conversation
    /// ("unreads/C2", "section:3/C2"). Use it as the list identity; the same
    /// conversation can sit in two sections, so `id` repeats.
    pub key: String,
    /// The conversation id, what the app opens.
    pub id: String,
    /// Localised; a person nobody could name reads as "Unknown".
    pub label: String,
    pub kind: SidebarKind,
    pub unread: bool,
    /// Mentions badge the row; they never make it unread.
    pub mentions: i32,
    pub muted: bool,
    /// The notification level, `Default` when not set.
    pub level: SidebarLevel,
    /// A direct message's peer; `None` for other kinds and while unknown.
    pub presence: Option<SidebarPresence>,
    /// A group's other members; 0 for others.
    pub members: i32,
    /// A live call is on here: the number of people in it.
    pub live_call: Option<i32>,
    /// The channel is shared with other organisations.
    pub external: bool,
    /// A direct message's peer (a user id), for their status.
    pub peer: Option<String>,
    /// A direct message's peer's custom status emoji, only while it has a
    /// unicode glyph and has not ended at the request's `now`.
    pub status: Option<SidebarStatus>,
    /// Localised, one phrase for a screen reader: name, kind, then what is
    /// true of the row (unread, mentions, muted, presence, live call, shared,
    /// status, members). Read it as is.
    pub accessibility_label: String,
    /// The initials of a direct message's peer, for its avatar; empty for
    /// other kinds and while the peer is unknown.
    #[uniffi(default = "")]
    pub initials: String,
}

/// A person's status emoji, resolved by the core: the apps draw it as is.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct SidebarStatus {
    /// The emoji, as text.
    pub glyph: String,
    /// The status text (the tooltip), `None` when blank.
    pub text: Option<String>,
    /// The accessibility label: the text, or the glyph without one.
    pub label: String,
}

/// The row ending a capped section.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct SidebarShowMore {
    /// Rows the folded section leaves out.
    pub hidden: i32,
    /// The section lists every row and offers to fold the rest away.
    pub expanded: bool,
    /// Localised: "Show more (3)" or "Show fewer".
    pub label: String,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct SidebarSectionView {
    pub key: SidebarSectionKey,
    /// Localised, or the name the user gave their own section.
    pub title: String,
    pub collapsed: bool,
    /// Whether the user can fold it (never "Unreads").
    pub collapsible: bool,
    pub rows: Vec<SidebarRowView>,
    pub more: Option<SidebarShowMore>,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct SidebarView {
    pub sections: Vec<SidebarSectionView>,
    /// Unix seconds the earliest status on show ends at, `None` when none
    /// ends. Pull the sidebar again then (one deadline, no timer to repeat):
    /// the status is gone by that time.
    pub next_expiry: Option<i64>,
}

/// A count as the apps get it: signed, saturating.
fn count(n: impl TryInto<i32>) -> i32 {
    n.try_into().unwrap_or(i32::MAX)
}

fn conv(id: &str) -> ConversationId {
    ConversationId(std::sync::Arc::from(id))
}

/// The core's sections for `request`.
fn sections(
    state: &WorkspaceState,
    request: &SidebarRequest,
    settings: &SidebarSettings,
    unknown: &str,
) -> Vec<SidebarSection> {
    let selected = request.selected.as_deref().map(conv);
    let pinned = request.pinned.as_deref().map(conv);
    let collapsed: BTreeSet<SectionKey> =
        request.collapsed.iter().copied().map(Into::into).collect();
    core::sections(
        state,
        &MemberIndex::build(state),
        &SidebarQuery {
            selected: selected.as_ref(),
            pinned: pinned.as_ref(),
            dms_expanded: request.dms_expanded,
            collapsed: &collapsed,
            settings,
            unknown_name: unknown,
        },
    )
}

/// The conversation `step` picks from the rows `view` lists for `request`,
/// given the selected one.
pub(crate) fn navigate(
    state: &WorkspaceState,
    request: &SidebarRequest,
    settings: &SidebarSettings,
    l: &i18n::Localizer,
    step: impl FnOnce(&[core::NavRow<'_>], Option<&ConversationId>) -> Option<ConversationId>,
) -> Option<String> {
    let unknown = core::unknown_name(l);
    let sections = sections(state, request, settings, &unknown);
    let selected = request.selected.as_deref().map(conv);
    step(&core::nav_rows(&sections), selected.as_ref()).map(|c| c.0.to_string())
}

/// The sidebar of `state` for `request`, in the language of `l`.
pub(crate) fn view(
    state: &WorkspaceState,
    request: &SidebarRequest,
    settings: &SidebarSettings,
    l: &i18n::Localizer,
) -> SidebarView {
    let unknown = core::unknown_name(l);
    let now = request.now.unwrap_or_else(unix_now);
    let sections = sections(state, request, settings, &unknown);
    let marks: Vec<core::StatusMark> = sections
        .iter()
        .flat_map(|s| &s.rows)
        .filter_map(|r| r.peer.as_ref())
        .filter_map(|p| core::StatusMark::of_user(state, p))
        .collect();
    let next_expiry = core::earliest_expiry(marks.iter(), now);
    SidebarView {
        sections: sections
            .into_iter()
            .map(|s| section(state, s, l, &unknown, now))
            .collect(),
        next_expiry,
    }
}

fn section(
    state: &WorkspaceState,
    s: SidebarSection,
    l: &i18n::Localizer,
    unknown: &str,
    now: i64,
) -> SidebarSectionView {
    let prefix = s.key.key();
    SidebarSectionView {
        key: s.key.into(),
        title: core::title_text(&s.title, l),
        collapsed: s.collapsed,
        collapsible: s.key.collapsible(),
        rows: s
            .rows
            .into_iter()
            .map(|r| row(state, r, &prefix, unknown, now, l))
            .collect(),
        more: s.more.map(|m| SidebarShowMore {
            hidden: count(m.hidden),
            expanded: m.expanded,
            label: core::show_more_text(&m, l),
        }),
    }
}

fn row(
    state: &WorkspaceState,
    r: core::SidebarRow,
    section: &str,
    unknown: &str,
    now: i64,
    l: &i18n::Localizer,
) -> SidebarRowView {
    let label = core::label_text(&r.label, unknown);
    let mark = r
        .peer
        .as_ref()
        .and_then(|p| core::StatusMark::of_user(state, p))
        .filter(|m| m.visible(now));
    let accessibility_label = core::accessibility_label(&r, &label, mark.as_ref(), l);
    let initials = match (&r.label, r.kind) {
        (core::RowLabel::Name(n), ConversationKind::Direct) => domain::initials(n),
        _ => String::new(),
    };
    SidebarRowView {
        initials,
        key: format!("{section}/{}", r.id.0),
        id: r.id.0.to_string(),
        label: label.to_string(),
        kind: match r.kind {
            ConversationKind::Channel => SidebarKind::Channel,
            ConversationKind::PrivateChannel => SidebarKind::PrivateChannel,
            ConversationKind::Direct => SidebarKind::Direct,
            ConversationKind::Group => SidebarKind::Group,
        },
        unread: r.unread,
        mentions: count(r.mentions),
        muted: r.muted,
        level: match r.level {
            NotifyLevel::Default => SidebarLevel::Default,
            NotifyLevel::All => SidebarLevel::All,
            NotifyLevel::Mentions => SidebarLevel::Mentions,
            NotifyLevel::Nothing => SidebarLevel::Nothing,
        },
        presence: r.presence.map(|p| match p {
            Presence::Active => SidebarPresence::Active,
            Presence::Away => SidebarPresence::Away,
        }),
        members: count(r.members),
        live_call: r.live_call.map(count),
        external: r.external,
        status: mark.map(|m| SidebarStatus {
            label: m.label().to_string(),
            glyph: m.glyph.to_string(),
            text: m.text.as_deref().map(str::to_string),
        }),
        accessibility_label,
        peer: r.peer.map(|p| p.0.to_string()),
    }
}

/// `request` after the user opened `id`: it is the selection, and it is
/// pinned in "Unreads" when it was unread and not muted. Opening the
/// conversation already shown changes nothing. The other fields stay.
pub(crate) fn select(state: &WorkspaceState, request: &SidebarRequest, id: &str) -> SidebarRequest {
    let prev = core::Selection {
        selected: request.selected.as_deref().map(conv),
        pinned: request.pinned.as_deref().map(conv),
    };
    let next = core::select(&prev, &conv(id), state);
    SidebarRequest {
        selected: next.selected.map(|c| c.0.to_string()),
        pinned: next.pinned.map(|c| c.0.to_string()),
        ..request.clone()
    }
}

/// The system clock in unix seconds, for a request that names none.
fn unix_now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| i64::try_from(d.as_secs()).unwrap_or(i64::MAX))
}

/// `select` for a state a test built.
#[cfg(feature = "test-support")]
pub fn sidebar_select_for(
    state: &WorkspaceState,
    request: &SidebarRequest,
    id: &str,
) -> SidebarRequest {
    select(state, request, id)
}

/// `view` for a state a test built, in the language `locale` names.
#[cfg(feature = "test-support")]
pub fn sidebar_view_for(
    state: &WorkspaceState,
    request: &SidebarRequest,
    locale: &str,
) -> SidebarView {
    view(
        state,
        request,
        &SidebarSettings::default(),
        &crate::localizer_for(locale),
    )
}
