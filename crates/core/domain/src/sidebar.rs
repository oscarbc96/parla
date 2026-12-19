//! GPUI-free sidebar logic: which conversations the sidebar lists, in which
//! sections and order, how a conversation is named and whether it is muted.
//! Pure functions over [`WorkspaceState`], shared by every client; a client
//! only draws the result and adds what it alone knows (the open row, drafts).
//! Titles and labels are i18n ids and names: the client localises them.

use std::borrow::Cow;
use std::collections::{BTreeSet, HashMap};
use std::sync::Arc;

use settings::{SidebarSettings, SidebarSort};

use crate::{
    Conversation, ConversationId, ConversationKind, DIRECT_MESSAGES_SHOWN, Member, NotifyLevel,
    Status, UserId, WorkspaceState,
};

/// A titled group of sidebar rows the user can collapse (per workspace).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum SectionKey {
    Starred,
    Unreads,
    /// One of the user's own sections (`sidebar.sections`), by its id.
    Custom(u32),
    Channels,
    DirectMessages,
}

impl SectionKey {
    /// The built-in sections (custom ones come from the settings).
    pub const ALL: &'static [SectionKey] = &[
        SectionKey::Starred,
        SectionKey::Unreads,
        SectionKey::Channels,
        SectionKey::DirectMessages,
    ];

    /// Whether the user can fold it. Unreads cannot: folding it would hide
    /// exactly what it is for.
    pub fn collapsible(self) -> bool {
        self != SectionKey::Unreads
    }

    /// The header's test selector.
    pub fn selector(self) -> Cow<'static, str> {
        match self {
            SectionKey::Starred => "sidebar-section-starred".into(),
            SectionKey::Unreads => "sidebar-section-unreads".into(),
            SectionKey::Custom(id) => format!("sidebar-section-custom-{id}").into(),
            SectionKey::Channels => "sidebar-section-channels".into(),
            SectionKey::DirectMessages => "sidebar-section-direct_messages".into(),
        }
    }

    /// The stable name the store keeps for a collapsed section.
    pub fn key(self) -> Cow<'static, str> {
        match self {
            SectionKey::Starred => "starred".into(),
            SectionKey::Unreads => "unreads".into(),
            SectionKey::Custom(id) => format!("section:{id}").into(),
            SectionKey::Channels => "channels".into(),
            SectionKey::DirectMessages => "direct_messages".into(),
        }
    }

    pub fn from_key(key: &str) -> Option<Self> {
        if let Some(id) = key.strip_prefix("section:") {
            return id.parse().ok().map(SectionKey::Custom);
        }
        Self::ALL.iter().copied().find(|s| s.key() == key)
    }
}

/// Handle to display-name lookup for group labels, built once per member
/// update instead of scanning every member for every participant of every row.
#[derive(Default, Debug, Clone)]
pub struct MemberIndex {
    /// Handle to display name (members with an empty display name are left out).
    names: HashMap<Arc<str>, Arc<str>>,
    /// The signed-in user's handle, left out of group labels.
    me: Option<Arc<str>>,
}

/// The one name rule for people: display name, else real name, else handle.
/// `None` only when the member has none of them.
pub fn best_name(m: &Member) -> Option<Arc<str>> {
    [&m.display_name, &m.real_name, &m.handle]
        .into_iter()
        .find(|n| !n.is_empty())
        .cloned()
}

impl MemberIndex {
    pub fn build(state: &WorkspaceState) -> Self {
        let me = state
            .self_user
            .as_ref()
            .and_then(|u| state.members.get(u))
            .map(|m| m.handle.clone())
            .filter(|h| !h.is_empty());
        let names = state
            .members
            .values()
            .filter(|m| !m.handle.is_empty())
            .filter_map(|m| best_name(m).map(|n| (m.handle.clone(), n)))
            .collect();
        Self { names, me }
    }

    /// Applies one member update in place. Returns true when a label can change
    /// (display name or handle changed, or it is the signed-in user), so
    /// profile and presence updates that touch neither leave the rows alone.
    pub fn update(&mut self, old: Option<&Member>, new: &Member, is_self: bool) -> bool {
        let before = old.map(|m| (&m.handle, &m.display_name, &m.real_name));
        if before == Some((&new.handle, &new.display_name, &new.real_name)) && !is_self {
            return false;
        }
        if let Some(o) = old
            && !o.handle.is_empty()
        {
            self.names.remove(&o.handle);
        }
        if !new.handle.is_empty()
            && let Some(n) = best_name(new)
        {
            self.names.insert(new.handle.clone(), n);
        }
        if is_self {
            self.me = Some(new.handle.clone()).filter(|h| !h.is_empty());
        }
        true
    }
}

/// A group's other participants as a comma-separated list of display names.
/// A participant whose member is not loaded yet shows its handle (never a raw
/// id), and the label updates when the member arrives. The signed-in user is left out.
fn group_label(index: &MemberIndex, participants: &[Arc<str>]) -> Arc<str> {
    let names: Vec<&str> = participants
        .iter()
        .filter(|h| Some(*h) != index.me.as_ref())
        .map(|h| match index.names.get(h) {
            Some(n) => &**n,
            None => &**h,
        })
        .collect();
    names.join(", ").into()
}

/// A group's other members by id, as a comma-separated list of names. `None`
/// when the provider gave no ids or none of them is loaded yet (the handles in
/// the group's name serve until then). Members still being looked up are left
/// out and join the label when they arrive.
pub fn group_member_names(state: &WorkspaceState, c: &Conversation) -> Option<Arc<str>> {
    let names: Vec<Arc<str>> = c
        .member_ids
        .iter()
        .filter(|u| state.self_user.as_ref() != Some(*u))
        .filter_map(|u| state.members.get(u).and_then(best_name))
        .collect();
    (!names.is_empty()).then(|| names.join(", ").into())
}

/// What a row is called: a name, or the neutral "Unknown" placeholder the
/// client localises. Never a raw provider id.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RowLabel {
    Name(Arc<str>),
    Unknown,
}

/// The display name of a conversation: group participants, a DM's peer, else
/// the conversation name. A DM whose peer is not resolved reads as
/// [`RowLabel::Unknown`], never as the raw provider id.
pub fn conversation_label(
    state: &WorkspaceState,
    index: &MemberIndex,
    c: &Conversation,
) -> RowLabel {
    // Members by id: a member with no handle (or one that differs from the
    // handle in the group's internal name) still gets its name.
    if matches!(c.kind, ConversationKind::Group)
        && let Some(names) = group_member_names(state, c)
    {
        return RowLabel::Name(names);
    }
    match (&c.kind, &c.peer) {
        (ConversationKind::Group, _) if !c.participants.is_empty() => {
            RowLabel::Name(group_label(index, &c.participants))
        }
        (ConversationKind::Direct, Some(p)) => state
            .members
            .get(p)
            .and_then(best_name)
            .map_or(RowLabel::Unknown, RowLabel::Name),
        (ConversationKind::Direct | ConversationKind::Group, _) if c.name.is_empty() => {
            RowLabel::Unknown
        }
        _ => RowLabel::Name(c.name.clone()),
    }
}

/// The mute flag in force: the user's own (provider or Parla), else the conversation's.
pub fn is_muted(state: &WorkspaceState, c: &Conversation) -> bool {
    // A timed mute shows the mark until its timer ends it.
    state.is_muted(c)
        || state
            .local_notify_extras
            .get(&c.id)
            .is_some_and(|e| e.mute_until.is_some())
}

/// A person's presence as far as it is known. Their do-not-disturb state is
/// not known for other people, so there is no such variant.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Presence {
    Active,
    Away,
}

/// The peer's presence for a direct message (`None` for other kinds or unknown).
pub fn peer_presence(state: &WorkspaceState, c: &Conversation) -> Option<Presence> {
    match (&c.kind, &c.peer) {
        (ConversationKind::Direct, Some(p)) => state.presence.get(p).map(|active| {
            if *active {
                Presence::Active
            } else {
                Presence::Away
            }
        }),
        _ => None,
    }
}

/// `u`'s status: the member's, else the loaded profile's.
pub fn user_status<'a>(state: &'a WorkspaceState, u: &UserId) -> Option<&'a Status> {
    state
        .members
        .get(u)
        .and_then(|m| m.status.as_ref())
        .or_else(|| state.profiles.get(u).and_then(|p| p.status.as_ref()))
}

/// A person's custom status emoji beside their name (sidebar direct
/// messages, People cards, `@` suggestions), as plain data: the clients draw
/// it, none of them redoes the emoji or the expiry rule. Unicode glyphs only;
/// a status without one has no mark.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StatusMark {
    pub glyph: Arc<str>,
    /// The status text, `None` when blank (no tooltip then).
    pub text: Option<Arc<str>>,
    /// Unix seconds the status ends at.
    pub expires: Option<i64>,
}

impl StatusMark {
    /// The mark of `s`; `None` when it has no unicode glyph.
    pub fn new(s: Option<&Status>) -> Option<Self> {
        let s = s?;
        let glyph = s.emoji.as_ref()?.unicode.clone()?;
        let text = s.text.trim();
        Some(Self {
            glyph: Arc::from(&*glyph),
            text: (!text.is_empty()).then(|| Arc::from(text)),
            expires: s.expires,
        })
    }

    /// The mark of `u`'s current status in `state`: member first, then profile.
    pub fn of_user(state: &WorkspaceState, u: &UserId) -> Option<Self> {
        Self::new(user_status(state, u))
    }

    /// Not expired at `now` (unix seconds); the caller passes the clock.
    pub fn visible(&self, now: i64) -> bool {
        self.expires.is_none_or(|e| e > now)
    }

    /// The accessible label: the status text, or the glyph without one.
    pub fn label(&self) -> Arc<str> {
        self.text.clone().unwrap_or_else(|| self.glyph.clone())
    }
}

/// The earliest expiry among the marks still visible at `now`, in unix seconds.
pub fn earliest_expiry<'a>(marks: impl Iterator<Item = &'a StatusMark>, now: i64) -> Option<i64> {
    marks
        .filter(|m| m.visible(now))
        .filter_map(|m| m.expires)
        .min()
}

/// Which conversation is on screen and which one the sidebar keeps listed
/// under "Unreads" while it stays open.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Selection {
    pub selected: Option<ConversationId>,
    /// The selected conversation, when it was unread and not muted as it was
    /// opened: it stays in "Unreads" so the list does not jump under the cursor.
    pub pinned: Option<ConversationId>,
}

/// The selection after opening `id`. Opening the conversation already shown
/// changes nothing (its pin stays); opening another pins it when it is unread
/// and not muted.
pub fn select(prev: &Selection, id: &ConversationId, state: &WorkspaceState) -> Selection {
    if prev.selected.as_ref() == Some(id) {
        return prev.clone();
    }
    Selection {
        selected: Some(id.clone()),
        pinned: state
            .conversations
            .get(id)
            .filter(|c| c.unread && !state.is_muted(c))
            .map(|c| c.id.clone()),
    }
}

/// A section's title: a catalog id of the client's own strings, or the name
/// the user gave their own section.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SectionTitle {
    /// `sidebar-starred`, `sidebar-unreads`, `sidebar-channels` or
    /// `sidebar-direct-messages`.
    Id(&'static str),
    Custom(Arc<str>),
}

/// The "show more" row ending a capped section.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ShowMore {
    /// Rows the collapsed section leaves out.
    pub hidden: usize,
    /// The section lists every row and offers to fold the rest away.
    pub expanded: bool,
}

/// One conversation row, without what only the client knows (whether it is
/// open, its draft, its status mark).
#[derive(Clone, Debug, PartialEq)]
pub struct SidebarRow {
    pub id: ConversationId,
    pub label: RowLabel,
    pub kind: ConversationKind,
    pub unread: bool,
    /// Mentions, thread mentions included: they badge the row, never make it unread.
    pub mentions: u32,
    pub muted: bool,
    /// The notification level, when not the default.
    pub level: NotifyLevel,
    /// A direct message's peer; `None` for other kinds and while unknown.
    pub presence: Option<Presence>,
    /// A group's other members; 0 for others.
    pub members: u32,
    /// A live call is live here: the number of people in it.
    pub live_call: Option<u32>,
    /// The channel is shared with other organisations.
    pub external: bool,
    /// A direct message's peer, for their status.
    pub peer: Option<UserId>,
}

/// A section as the sidebar lists it.
#[derive(Clone, Debug, PartialEq)]
pub struct SidebarSection {
    pub key: SectionKey,
    pub title: SectionTitle,
    pub collapsed: bool,
    pub rows: Vec<SidebarRow>,
    /// Ends the "Direct messages" section when it holds more than
    /// [`DIRECT_MESSAGES_SHOWN`]; `None` while folded or short.
    pub more: Option<ShowMore>,
}

/// What the sidebar is asked to list.
#[derive(Clone, Copy)]
pub struct SidebarQuery<'a> {
    /// The conversation on screen.
    pub selected: Option<&'a ConversationId>,
    /// The conversation that was unread when opened: it stays in "Unreads"
    /// while it stays open, so the list does not jump under the cursor.
    pub pinned: Option<&'a ConversationId>,
    /// "Direct messages" lists every row instead of the most recent ones.
    pub dms_expanded: bool,
    pub collapsed: &'a BTreeSet<SectionKey>,
    pub settings: &'a SidebarSettings,
    /// The localised "Unknown" name, which only places an unresolved person
    /// in the alphabetical sorts (it is lowercased here).
    pub unknown_name: &'a str,
}

fn row(state: &WorkspaceState, index: &MemberIndex, c: &Conversation) -> SidebarRow {
    let prefs = state.prefs_for(&c.id);
    SidebarRow {
        id: c.id.clone(),
        label: conversation_label(state, index, c),
        kind: c.kind,
        unread: c.unread,
        // Thread mentions badge the row; they never make it unread (bold).
        mentions: c.badge(),
        muted: is_muted(state, c),
        level: prefs.map(|p| p.level).unwrap_or_default(),
        presence: peer_presence(state, c),
        members: match c.kind {
            ConversationKind::Group => {
                let n = if c.participants.is_empty() {
                    c.member_ids.len()
                } else {
                    c.participants.len()
                };
                u32::try_from(n).unwrap_or(u32::MAX)
            }
            _ => 0,
        },
        live_call: state
            .live_calls
            .get(&c.id)
            .map(|h| u32::try_from(h.participants.len()).unwrap_or(u32::MAX)),
        external: c.external,
        peer: match (&c.kind, &c.peer) {
            (ConversationKind::Direct, Some(p)) => Some(p.clone()),
            _ => None,
        },
    }
}

/// Sections "Starred" (the user's starred conversations, by name; hidden when
/// none), "Unreads" (when enabled: unread, non-muted conversations, mentions
/// first, then latest activity), the user's own sections (shown while empty),
/// "Channels" (member channels, alphabetical or by latest activity per
/// `settings.sort`) and "Direct messages" (DMs and groups, latest activity
/// first). Archived conversations and closed DMs are hidden. Starred
/// conversations leave every other section but "Unreads"; a conversation in
/// several of the user's sections stays in the first. A collapsed section
/// keeps its unread, badged and open rows.
///
/// `q.unknown_name` only places unresolved people in the alphabetical sorts;
/// the output carries ids and names, not text.
pub fn sections(
    state: &WorkspaceState,
    index: &MemberIndex,
    q: &SidebarQuery<'_>,
) -> Vec<SidebarSection> {
    let SidebarQuery {
        selected,
        pinned,
        dms_expanded,
        collapsed,
        settings,
        unknown_name,
    } = *q;
    let unknown = unknown_name.to_lowercase();
    let sort_name = |c: &Conversation| match conversation_label(state, index, c) {
        RowLabel::Name(n) => n.to_lowercase(),
        RowLabel::Unknown => unknown.clone(),
    };
    let visible = || {
        state
            .conversations
            .values()
            // Direct messages are the user's own, joined or not.
            .filter(|c| {
                (c.is_member
                    || matches!(c.kind, ConversationKind::Direct | ConversationKind::Group))
                    && !c.is_archived
            })
    };
    // Starred conversations leave their own section for "Starred" (the user's
    // own list, kept by Parla), listed by name.
    let mut starred: Vec<&Conversation> = visible()
        .filter(|c| state.starred.contains(&c.id))
        // Closed DMs stay hidden here too, except the one on screen.
        .filter(|c| {
            !matches!(c.kind, ConversationKind::Direct | ConversationKind::Group)
                || c.is_open
                || selected == Some(&c.id)
        })
        .collect();
    starred.sort_by_cached_key(|c| (sort_name(c), c.id.clone()));
    // The user's own sections claim their conversations (the first section
    // wins a conversation listed twice); a starred one stays in Starred.
    let mut claimed: HashMap<&str, usize> = HashMap::new();
    for (i, sec) in settings.sections.iter().enumerate() {
        for c in &sec.conversations {
            claimed.entry(c.as_str()).or_insert(i);
        }
    }
    let mut customs: Vec<Vec<&Conversation>> = vec![Vec::new(); settings.sections.len()];
    if !claimed.is_empty() {
        for c in visible().filter(|c| !state.starred.contains(&c.id)) {
            let Some(&i) = claimed.get(&*c.id.0) else {
                continue;
            };
            // Closed DMs stay hidden here too, except the one on screen.
            if matches!(c.kind, ConversationKind::Direct | ConversationKind::Group)
                && !c.is_open
                && selected != Some(&c.id)
            {
                continue;
            }
            customs[i].push(c);
        }
        for list in &mut customs {
            match settings.sort {
                SidebarSort::Alphabetical => {
                    list.sort_by_cached_key(|c| (sort_name(c), c.id.clone()))
                }
                SidebarSort::Recent => {
                    list.sort_by(|a, b| b.latest.cmp(&a.latest).then_with(|| a.id.cmp(&b.id)))
                }
            }
        }
    }
    let mut channels: Vec<&Conversation> = visible()
        .filter(|c| !state.starred.contains(&c.id))
        .filter(|c| !claimed.contains_key(&*c.id.0))
        .filter(|c| {
            matches!(
                c.kind,
                ConversationKind::Channel | ConversationKind::PrivateChannel
            )
        })
        .collect();
    match settings.sort {
        SidebarSort::Alphabetical => {
            channels.sort_by_cached_key(|c| (c.name.to_lowercase(), c.id.clone()))
        }
        SidebarSort::Recent => channels.sort_by_cached_key(|c| {
            (
                std::cmp::Reverse(c.latest.clone()),
                c.name.to_lowercase(),
                c.id.clone(),
            )
        }),
    }
    // Closed DMs stay hidden (until a new message opens them), except the one
    // on screen.
    let mut dms: Vec<&Conversation> = visible()
        .filter(|c| !state.starred.contains(&c.id))
        .filter(|c| !claimed.contains_key(&*c.id.0))
        .filter(|c| matches!(c.kind, ConversationKind::Direct | ConversationKind::Group))
        .filter(|c| c.is_open || selected == Some(&c.id))
        .collect();
    dms.sort_by(|a, b| b.latest.cmp(&a.latest).then_with(|| a.id.cmp(&b.id)));
    let total_dms = dms.len();
    if !dms_expanded && total_dms > DIRECT_MESSAGES_SHOWN {
        // The most recent stay, and so do unread ones and the open one.
        let mut rank = 0;
        dms.retain(|c| {
            rank += 1;
            rank <= DIRECT_MESSAGES_SHOWN || c.unread || c.badge() > 0 || selected == Some(&c.id)
        });
    }
    let hidden_dms = total_dms - dms.len();

    let mut unreads: Vec<&Conversation> = if settings.show_unreads_section {
        visible()
            .filter(|c| c.is_open || selected == Some(&c.id))
            .filter(|c| {
                (c.unread && !is_muted(state, c)) || (pinned == Some(&c.id) && selected == pinned)
            })
            .collect()
    } else {
        Vec::new()
    };
    unreads.sort_by(|a, b| {
        (b.mentions > 0)
            .cmp(&(a.mentions > 0))
            .then_with(|| b.latest.cmp(&a.latest))
            .then_with(|| a.id.cmp(&b.id))
    });

    let mut out = Vec::with_capacity(settings.sections.len() + 4);
    // A collapsed section keeps what still asks for attention: unread rows
    // and the conversation on screen.
    let keep = |c: &&Conversation| {
        selected == Some(&c.id) || (c.unread && !is_muted(state, c)) || c.badge() > 0
    };
    let section = |out: &mut Vec<SidebarSection>,
                   key: SectionKey,
                   title: SectionTitle,
                   list: Vec<&Conversation>| {
        // The user's own sections show while empty, to drop rows into.
        if list.is_empty() && !matches!(key, SectionKey::Custom(_)) {
            return false;
        }
        let folded = key.collapsible() && collapsed.contains(&key);
        let mut rows = Vec::with_capacity(list.len());
        rows.extend(
            list.into_iter()
                .filter(|c| !folded || keep(c))
                .map(|c| row(state, index, c)),
        );
        out.push(SidebarSection {
            key,
            title,
            collapsed: folded,
            rows,
            more: None,
        });
        !folded
    };
    section(
        &mut out,
        SectionKey::Starred,
        SectionTitle::Id("sidebar-starred"),
        starred,
    );
    section(
        &mut out,
        SectionKey::Unreads,
        SectionTitle::Id("sidebar-unreads"),
        unreads,
    );
    for (sec, list) in settings.sections.iter().zip(customs) {
        section(
            &mut out,
            SectionKey::Custom(sec.id),
            SectionTitle::Custom(Arc::from(sec.name.as_str())),
            list,
        );
    }
    section(
        &mut out,
        SectionKey::Channels,
        SectionTitle::Id("sidebar-channels"),
        channels,
    );
    let open = section(
        &mut out,
        SectionKey::DirectMessages,
        SectionTitle::Id("sidebar-direct-messages"),
        dms,
    );
    if open && let Some(last) = out.last_mut() {
        if hidden_dms > 0 {
            last.more = Some(ShowMore {
                hidden: hidden_dms,
                expanded: false,
            });
        } else if dms_expanded && total_dms > DIRECT_MESSAGES_SHOWN {
            last.more = Some(ShowMore {
                hidden: 0,
                expanded: true,
            });
        }
    }
    out
}

// ---------- navigation ----------
//
// Moving between conversations over the rows as shown, top to bottom. A
// conversation listed twice counts where it comes first.

/// One conversation row as navigation sees it.
#[derive(Clone, Copy, Debug)]
pub struct NavRow<'a> {
    pub id: &'a ConversationId,
    pub unread: bool,
    pub muted: bool,
}

/// The rows of `sections`, in the order the sidebar lists them.
pub fn nav_rows(sections: &[SidebarSection]) -> Vec<NavRow<'_>> {
    sections
        .iter()
        .flat_map(|s| &s.rows)
        .map(|r| NavRow {
            id: &r.id,
            unread: r.unread,
            muted: r.muted,
        })
        .collect()
}

fn unread_order<'a>(rows: &[NavRow<'a>]) -> Vec<&'a ConversationId> {
    let mut order: Vec<&ConversationId> = Vec::new();
    for r in rows {
        if r.unread && !r.muted && !order.contains(&r.id) {
            order.push(r.id);
        }
    }
    order
}

/// The unread, non-muted conversation to open after `selected` (in row order,
/// wrapping). `None` when nothing is unread or only `selected` is.
pub fn next_unread(
    rows: &[NavRow<'_>],
    selected: Option<&ConversationId>,
) -> Option<ConversationId> {
    let order = unread_order(rows);
    let next = match selected.and_then(|s| order.iter().position(|id| *id == s)) {
        Some(i) => order.get((i + 1) % order.len().max(1)).copied(),
        None => {
            // Not itself unread: the first unread row below it, else the first.
            let at = selected.and_then(|s| rows.iter().position(|r| r.id == s));
            let after = at.and_then(|a| {
                rows[a + 1..]
                    .iter()
                    .find(|r| r.unread && !r.muted)
                    .map(|r| r.id)
            });
            after.or_else(|| order.first().copied())
        }
    };
    next.filter(|id| Some(*id) != selected).cloned()
}

/// The unread, non-muted conversation to open before `selected` (in row
/// order, wrapping). `None` when nothing is unread or only `selected` is.
pub fn prev_unread(
    rows: &[NavRow<'_>],
    selected: Option<&ConversationId>,
) -> Option<ConversationId> {
    let order = unread_order(rows);
    let prev = match selected.and_then(|s| order.iter().position(|id| *id == s)) {
        Some(i) => order.get((i + order.len() - 1) % order.len()).copied(),
        None => {
            // Not itself unread: the last unread row above it, else the last.
            let at = selected.and_then(|s| rows.iter().position(|r| r.id == s));
            let before = at.and_then(|a| {
                rows[..a]
                    .iter()
                    .rev()
                    .find(|r| r.unread && !r.muted)
                    .map(|r| r.id)
            });
            before.or_else(|| order.last().copied())
        }
    };
    prev.filter(|id| Some(*id) != selected).cloned()
}

/// The conversation after (`forward`) or before `selected` in sidebar order,
/// wrapping; muted ones count. Nothing selected: the first (or the last).
/// `None` when there is no other conversation.
pub fn adjacent_conversation(
    rows: &[NavRow<'_>],
    selected: Option<&ConversationId>,
    forward: bool,
) -> Option<ConversationId> {
    let mut order: Vec<&ConversationId> = Vec::new();
    for r in rows {
        if !order.contains(&r.id) {
            order.push(r.id);
        }
    }
    let n = order.len();
    let next = match selected.and_then(|s| order.iter().position(|id| *id == s)) {
        Some(i) if forward => order[(i + 1) % n],
        Some(i) => order[(i + n - 1) % n],
        None if forward => *order.first()?,
        None => *order.last()?,
    };
    Some(next).filter(|id| Some(*id) != selected).cloned()
}

// ---------- text ----------
//
// The words the sections carry, from the core catalog (`i18n/*.ftl`), so the
// desktop and the phone apps read the same ones.

/// The localised name of a row nobody could name ("Unknown").
pub fn unknown_name(l: &i18n::Localizer) -> String {
    l.format("i18n", "name-unknown", None).into_owned()
}

/// A section's header text: the catalog string, or the user's own name.
pub fn title_text(title: &SectionTitle, l: &i18n::Localizer) -> String {
    match title {
        SectionTitle::Custom(name) => name.to_string(),
        SectionTitle::Id(id) => match *id {
            "sidebar-starred" => l.format("i18n", "sidebar-starred", None).into_owned(),
            "sidebar-unreads" => l.format("i18n", "sidebar-unreads", None).into_owned(),
            "sidebar-channels" => l.format("i18n", "sidebar-channels", None).into_owned(),
            "sidebar-direct-messages" => l
                .format("i18n", "sidebar-direct-messages", None)
                .into_owned(),
            other => other.to_string(),
        },
    }
}

/// A row's label; `unknown` is [`unknown_name`], computed once by the caller.
pub fn label_text(label: &RowLabel, unknown: &str) -> Arc<str> {
    match label {
        RowLabel::Name(n) => n.clone(),
        RowLabel::Unknown => Arc::from(unknown),
    }
}

/// What a screen reader says for a row, in one phrase: the name, the kind and
/// then only what is true of it (unread, mentions, muted, presence, live
/// call, shared, the status, a group's size). `name` is the row's text
/// ([`label_text`]); `status` is a mark still visible.
pub fn accessibility_label(
    row: &SidebarRow,
    name: &str,
    status: Option<&StatusMark>,
    l: &i18n::Localizer,
) -> String {
    let count = |n: u32| {
        let mut args = i18n::FluentArgs::new();
        args.set("count", n);
        args
    };
    let mut parts = vec![name.to_string()];
    parts.push(match row.kind {
        ConversationKind::Channel => l.format("i18n", "sidebar-a11y-channel", None).into_owned(),
        ConversationKind::PrivateChannel => l
            .format("i18n", "sidebar-a11y-private-channel", None)
            .into_owned(),
        ConversationKind::Direct => l.format("i18n", "sidebar-a11y-direct", None).into_owned(),
        ConversationKind::Group => l
            .format("i18n", "sidebar-a11y-group", Some(&count(row.members)))
            .into_owned(),
    });
    if row.unread {
        parts.push(l.format("i18n", "sidebar-a11y-unread", None).into_owned());
    }
    if row.mentions > 0 {
        parts.push(
            l.format("i18n", "sidebar-a11y-mentions", Some(&count(row.mentions)))
                .into_owned(),
        );
    }
    if row.muted {
        parts.push(l.format("i18n", "sidebar-a11y-muted", None).into_owned());
    }
    match row.presence {
        Some(Presence::Active) => {
            parts.push(l.format("i18n", "sidebar-a11y-active", None).into_owned())
        }
        Some(Presence::Away) => {
            parts.push(l.format("i18n", "sidebar-a11y-away", None).into_owned())
        }
        None => {}
    }
    if let Some(n) = row.live_call {
        parts.push(
            l.format("i18n", "sidebar-a11y-live-call", Some(&count(n)))
                .into_owned(),
        );
    }
    if row.external {
        parts.push(l.format("i18n", "sidebar-a11y-external", None).into_owned());
    }
    if let Some(m) = status {
        let mut args = i18n::FluentArgs::new();
        args.set("status", m.label().to_string());
        parts.push(
            l.format("i18n", "sidebar-a11y-status", Some(&args))
                .into_owned(),
        );
    }
    parts.join(", ")
}

/// The text of the "show more" row: "Show more (N)" while folded, "Show
/// fewer" once expanded.
pub fn show_more_text(more: &ShowMore, l: &i18n::Localizer) -> String {
    if more.expanded {
        return l.format("i18n", "sidebar-show-fewer", None).into_owned();
    }
    let mut args = i18n::FluentArgs::new();
    args.set("count", more.hidden);
    l.format("i18n", "sidebar-show-more", Some(&args))
        .into_owned()
}
