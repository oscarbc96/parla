//! Quick switcher (`workspace::QuickSwitch`): fuzzy jump to a conversation in any
//! workspace, or back to a thread or file opened lately.

use std::ops::Range;
use std::sync::Arc;

use crate::truncate::Ellipsize as _;
use domain::{
    ConversationId, FileId, FileKind, FileRef, ImageRef, Member, MessageId, PersonHit, PersonQuery,
    PersonTier, UserId, WorkspaceState, fold_diacritics, fold_into,
};
use gpui::{
    AnyElement, App, HighlightStyle, SharedString, StyledText, Window, actions, div, prelude::*,
};
use i18n::Localizer;
use settings::WorkspaceKey;
use themes::ActiveTheme;
use themes::metrics::{
    ICON_SIZE_MD, LAYOUT_AVATAR_XS, SPACE_3, SPACE_4, SPACE_5, SPACE_7, SPACE_9, font_size_2xs,
    font_size_md, font_size_xs, font_weight_bold, font_weight_medium, font_weight_semibold,
};

use crate::emoji_picker::fuzzy_score;
use crate::icon::{Icon, IconName};
use crate::picker::{Picker, PickerDelegate};
use crate::sidebar::SidebarView;

actions!(workspace, [QuickSwitch, GoBack, GoForward]);

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SwitchTarget {
    Conversation(ConversationId),
    Person(UserId),
    /// A thread opened lately, by its root message.
    Thread(MessageId),
    /// A file opened lately in a viewer.
    File(FileId),
    /// The "Message several people" action row of New message: it opens a
    /// picker, not a conversation, so it is never a recent.
    NewGroup,
    /// A place or command of the app (screens, Settings, plugins, workspaces).
    Go(Destination),
}

/// Somewhere ⌘K can jump to that is not a conversation, person, thread or file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Destination {
    /// A sidebar screen.
    Screen(SidebarView),
    /// A Settings page, by its stable id.
    SettingsPage(&'static str),
    /// A section heading of a Settings page: the page id and the heading's key.
    SettingsSection(&'static str, &'static str),
    /// A saved (Later) message.
    Saved(MessageId),
    /// An open plugin panel, by its view id.
    Panel(Arc<str>),
    /// A global app shortcut, by its id.
    Shortcut(Arc<str>),
    /// Another signed-in workspace (the row's `workspace`).
    Workspace,
    /// The advanced search screen.
    AdvancedSearch,
    /// The last row: search messages for the query.
    Search(SharedString),
}

/// What the switcher was opened for: the host builds the items to match, the
/// switcher names them.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SwitchScope {
    /// `workspace::QuickSwitch`: every conversation and person.
    #[default]
    All,
    /// The sidebar's New message: a channel or person to write to.
    Compose,
    /// The Channels "+": channels only.
    Channels,
    /// The Direct messages "+": people and direct messages only.
    People,
}

/// What a row is, for its leading icon or avatar.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SwitchKind {
    #[default]
    Channel,
    PrivateChannel,
    Direct,
    Group,
    Person,
    /// A thread opened lately.
    Thread,
    /// A file opened lately.
    File,
    /// The "Message several people" action row.
    NewGroup,
    /// A destination, with its own icon. Listed for an empty query only once
    /// opened.
    Icon(IconName),
}

/// The section a row is drawn under.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SwitchGroup {
    #[default]
    Channels,
    People,
    Recent,
    /// Action rows (no heading), drawn before every section.
    Actions,
    Screens,
    Settings,
    Threads,
    Saved,
    Plugins,
    Workspaces,
    /// The "Search messages for" row (no heading), after every section.
    Search,
}

/// How many [`SwitchGroup`]s there are.
const GROUPS: usize = 11;

impl SwitchGroup {
    fn index(self) -> usize {
        match self {
            SwitchGroup::Channels => 0,
            SwitchGroup::People => 1,
            SwitchGroup::Recent => 2,
            SwitchGroup::Actions => 3,
            SwitchGroup::Screens => 4,
            SwitchGroup::Settings => 5,
            SwitchGroup::Threads => 6,
            SwitchGroup::Saved => 7,
            SwitchGroup::Plugins => 8,
            SwitchGroup::Workspaces => 9,
            SwitchGroup::Search => 10,
        }
    }

    /// Where the section sits on screen: actions first, then by `index`.
    fn order(self) -> usize {
        match self {
            SwitchGroup::Actions => 0,
            other => other.index() + 1,
        }
    }

    /// A section only destinations fill: with one among the matches, sections
    /// are ordered by their best match instead.
    fn is_destination(self) -> bool {
        matches!(
            self,
            SwitchGroup::Screens
                | SwitchGroup::Settings
                | SwitchGroup::Threads
                | SwitchGroup::Saved
                | SwitchGroup::Plugins
                | SwitchGroup::Workspaces
        )
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SwitchItem {
    pub workspace: WorkspaceKey,
    pub target: SwitchTarget,
    pub label: SharedString,
    pub workspace_name: SharedString,
    pub unread: bool,
    pub mentions: u32,
    /// The user is in it (always for people); a channel found by browsing
    /// is not, and its row says so.
    pub joined: bool,
    /// The row's leading icon or avatar.
    pub kind: SwitchKind,
    /// Initials of a person's avatar.
    pub initials: SharedString,
    /// A person's picture (initials while it loads and when there is none).
    pub avatar: Option<ImageRef>,
    /// Active (true) or away (false), when known.
    pub presence: Option<bool>,
    /// The subtle line after the name: a person's title and local time.
    pub context: Option<SharedString>,
    /// The section the delegate draws the row under; set when the matches change.
    pub group: SwitchGroup,
    /// The meta text (workspace, unread count or context), built with the matches.
    pub meta: SharedString,
    /// Byte ranges of `label` that match the query, built with the matches.
    pub highlights: Vec<Range<usize>>,
    /// Text that also matches: what is known about a person
    /// ([`person_keywords`]), else lowercase text every query word must be in,
    /// such as a whole message. Empty for most rows.
    pub keywords: SharedString,
}

/// Longest matched field shown on a person's row, in characters.
const FIELD_CHARS: usize = 40;

/// Most matches kept; the picker shows a window of them.
const MAX_MATCHES: usize = 50;

/// Words of a thread's root shown after its place.
const THREAD_SNIPPET_WORDS: usize = 6;

/// Something opened lately, newest first: its workspace and what it is.
pub type RecentKey = (WorkspaceKey, SwitchTarget);

/// A thread opened lately, as a row: "Thread in #design: <first words>".
/// `place` names its conversation (`#design`, a person); `snippet` is the
/// root's plain text, when known.
pub fn thread_item(
    workspace: WorkspaceKey,
    workspace_name: SharedString,
    root: MessageId,
    place: &str,
    snippet: Option<&str>,
    l: &Localizer,
) -> SwitchItem {
    let words: Vec<&str> = snippet.unwrap_or_default().split_whitespace().collect();
    let label = if words.is_empty() {
        t!(l, "switcher-thread-bare", place = place).into_owned()
    } else {
        let mut first = words[..words.len().min(THREAD_SNIPPET_WORDS)].join(" ");
        if words.len() > THREAD_SNIPPET_WORDS {
            first.push('\u{2026}');
        }
        t!(l, "switcher-thread", place = place, snippet = first).into_owned()
    };
    recent_item(
        workspace,
        workspace_name,
        SwitchTarget::Thread(root),
        label,
        SwitchKind::Thread,
        None,
    )
}

/// A file opened lately, as a row: its name, and its kind in the meta.
pub fn file_item(
    workspace: WorkspaceKey,
    workspace_name: SharedString,
    file: &FileRef,
    l: &Localizer,
) -> SwitchItem {
    let name = file
        .title
        .as_deref()
        .filter(|t| !t.trim().is_empty())
        .unwrap_or(&file.name)
        .to_string();
    let kind = file_kind_label(file, l);
    recent_item(
        workspace,
        workspace_name,
        SwitchTarget::File(file.id.clone()),
        name,
        SwitchKind::File,
        Some(kind.into()),
    )
}

/// A file's kind as its row names it: image, video, PDF, ..., or else the
/// extension in capitals ("ZIP").
fn file_kind_label(file: &FileRef, l: &Localizer) -> String {
    match file.kind {
        FileKind::Image => t!(l, "switcher-file-image"),
        FileKind::Video => t!(l, "switcher-file-video"),
        FileKind::Audio => t!(l, "switcher-file-audio"),
        FileKind::Pdf => t!(l, "switcher-file-pdf"),
        FileKind::Snippet => t!(l, "switcher-file-snippet"),
        FileKind::List => t!(l, "switcher-file-list"),
        FileKind::Canvas => t!(l, "switcher-file-canvas"),
        FileKind::Other => {
            let ext = std::path::Path::new(file.name.as_ref())
                .extension()
                .and_then(|e| e.to_str())
                .filter(|e| !e.is_empty());
            match ext {
                Some(e) => return e.to_uppercase(),
                None => t!(l, "switcher-file-other"),
            }
        }
    }
    .into_owned()
}

/// The "Message several people..." row New message offers first.
pub fn new_group_item(workspace: WorkspaceKey, label: String) -> SwitchItem {
    let mut item = recent_item(
        workspace,
        SharedString::default(),
        SwitchTarget::NewGroup,
        label,
        SwitchKind::NewGroup,
        None,
    );
    item.group = SwitchGroup::Actions;
    item
}

fn recent_item(
    workspace: WorkspaceKey,
    workspace_name: SharedString,
    target: SwitchTarget,
    label: String,
    kind: SwitchKind,
    context: Option<SharedString>,
) -> SwitchItem {
    SwitchItem {
        workspace,
        target,
        label: label.into(),
        workspace_name,
        unread: false,
        mentions: 0,
        joined: true,
        kind,
        initials: SharedString::default(),
        avatar: None,
        presence: None,
        context,
        group: SwitchGroup::Recent,
        meta: SharedString::default(),
        highlights: Vec::new(),
        keywords: SharedString::default(),
    }
}

/// A destination row. `text` is also matched by its words (a message body);
/// `context` is the subtle line after the name.
pub fn destination_item(
    workspace: WorkspaceKey,
    workspace_name: SharedString,
    target: SwitchTarget,
    label: String,
    icon: IconName,
    context: Option<SharedString>,
    text: &str,
) -> SwitchItem {
    let mut item = recent_item(
        workspace,
        workspace_name,
        target,
        label,
        SwitchKind::Icon(icon),
        context,
    );
    item.keywords = text.to_lowercase().into();
    item
}

/// A person's subtle line: their job title and local time, when known.
pub fn person_context(
    m: &Member,
    now: jiff::Timestamp,
    clock: settings::Clock,
    l: &Localizer,
) -> Option<SharedString> {
    if m.title.is_none() && m.tz.is_none() {
        return None;
    }
    let mut parts: Vec<String> = Vec::new();
    if let Some(title) = m.title.as_ref().map(|t| t.trim()).filter(|t| !t.is_empty()) {
        parts.push(title.to_string());
    }
    if let Some(tz) =
        m.tz.as_deref()
            .and_then(|z| jiff::tz::TimeZone::get(z).ok())
    {
        parts.push(l.time(now, &tz, crate::message_row::hour_cycle(clock)));
    }
    (!parts.is_empty()).then(|| parts.join(" \u{b7} ").into())
}

/// What a person's row matches by: names, title, status, loaded profile, ...
pub fn person_keywords(m: &Member, state: &WorkspaceState, now: jiff::Timestamp) -> SharedString {
    domain::person_text(m, state.profiles.get(&m.id), now.as_second()).into()
}

/// The row of a person without a direct message; `None` without any name.
pub fn person_item(
    m: &Member,
    state: &WorkspaceState,
    workspace_name: SharedString,
    now: jiff::Timestamp,
    clock: settings::Clock,
    l: &Localizer,
) -> Option<SwitchItem> {
    let label = crate::sidebar::best_name(m)?;
    let mut item = recent_item(
        state.workspace.clone(),
        workspace_name,
        SwitchTarget::Person(m.id.clone()),
        label.to_string(),
        SwitchKind::Person,
        person_context(m, now, clock, l),
    );
    item.group = SwitchGroup::default();
    item.initials = crate::badge::initials(label.as_ref()).into();
    item.avatar = m.avatar_for(LAYOUT_AVATAR_XS.as_f32()).cloned();
    item.presence = state.presence.get(&m.id).copied();
    item.keywords = person_keywords(m, state, now);
    Some(item)
}

fn is_person(it: &SwitchItem) -> bool {
    matches!(
        it.kind,
        SwitchKind::Person | SwitchKind::Direct | SwitchKind::Group
    )
}

/// How a person's row matches. A row without keywords has only its label.
fn person_hit<'a>(it: &'a SwitchItem, query: &mut PersonQuery) -> Option<PersonHit<'a>> {
    if it.keywords.is_empty() {
        let tier = query.find(&format!("{}\n", it.label))?.tier;
        return Some(PersonHit { tier, field: None });
    }
    query.find(&it.keywords)
}

/// What to show of the field that matched, when the name does not explain the
/// row, cut to [`FIELD_CHARS`].
pub(crate) fn matched_field(it: &SwitchItem, query: &mut PersonQuery) -> Option<SharedString> {
    let field = is_person(it)
        .then(|| person_hit(it, query))
        .flatten()?
        .field?;
    Some(cut_field(field))
}

fn cut_field(field: &str) -> SharedString {
    let mut shown: String = field.chars().take(FIELD_CHARS).collect();
    if shown.len() < field.len() {
        shown.push('\u{2026}');
    }
    shown.into()
}

/// The score of a person's match on the scale of `fuzzy_score`, where every
/// further letter in a row adds 25.
fn person_score(tier: PersonTier, query: &str) -> i64 {
    let letters = 25 * query.chars().count() as i64;
    letters
        + match tier {
            PersonTier::Exact => 1000,
            PersonTier::NamePrefix => 10,
            PersonTier::WordPrefix => -10,
            PersonTier::Other => -20,
        }
}

/// What a query asks about people: without spaces around it or a leading "@".
fn people_query(query: &str) -> &str {
    query.trim().trim_start_matches('@').trim_start()
}

/// Indices into `items`, best first: fuzzy score of the label, plus a bonus for
/// what was opened lately (conversations, threads and files; newest most) and
/// for unread ones. An empty query lists recent, then unread, then the rest.
/// Equal scores keep the order of `items`, so a caller lists the active
/// workspace first. People also match by their keywords; accents do not count.
pub fn rank(items: &[SwitchItem], query: &str, recent: &[RecentKey]) -> Vec<usize> {
    scored(items, query, recent)
        .into_iter()
        .map(|(_, i)| i)
        .collect()
}

/// [`rank`] with the scores.
fn scored(items: &[SwitchItem], query: &str, recent: &[RecentKey]) -> Vec<(i64, usize)> {
    let query = query.trim();
    let folded = fold_diacritics(query);
    let mut people = PersonQuery::new(query);
    let lower = query.to_lowercase();
    let in_text = |it: &SwitchItem| {
        !it.keywords.is_empty() && lower.split_whitespace().all(|w| it.keywords.contains(w))
    };
    let recent_pos = |it: &SwitchItem| {
        recent
            .iter()
            .position(|(w, t)| *w == it.workspace && *t == it.target)
    };
    let mut scored: Vec<(i64, usize)> = items
        .iter()
        .enumerate()
        .filter_map(|(i, it)| {
            let fuzzy = if query.is_empty() {
                0
            } else {
                let label = fuzzy_score(&folded, &fold_diacritics(&it.label)).map(i64::from);
                let hit = is_person(it).then(|| person_hit(it, &mut people)).flatten();
                match (label, hit) {
                    (label, Some(hit)) => {
                        person_score(hit.tier, query).max(label.unwrap_or_default())
                    }
                    // Scattered letters of a name rank below any real match.
                    (Some(score), None) if is_person(it) && !it.keywords.is_empty() => {
                        score.min(person_score(PersonTier::Other, query) - 1)
                    }
                    (Some(score), None) => score,
                    (None, None) if !is_person(it) && in_text(it) => 0,
                    (None, None) => return None,
                }
            };
            let recent = recent_pos(it);
            let bonus = if query.is_empty() {
                match recent {
                    Some(p) => 2000 - p as i64,
                    None if it.unread || it.mentions > 0 => 1000,
                    None => 0,
                }
            } else {
                recent.map_or(0, |p| 10 + (20i64 - p as i64).max(0) / 2)
                    + if it.unread || it.mentions > 0 { 5 } else { 0 }
            };
            Some((fuzzy + bonus, i))
        })
        .collect();
    scored.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(&b.1)));
    scored
}

/// The section a row belongs to: anything opened lately (and every thread or
/// file row) is a recent, the rest are split into channels and people.
fn group_for(it: &SwitchItem, recent: &[RecentKey]) -> SwitchGroup {
    if it.target == SwitchTarget::NewGroup {
        return SwitchGroup::Actions;
    }
    if recent
        .iter()
        .any(|(w, t)| *w == it.workspace && *t == it.target)
    {
        return SwitchGroup::Recent;
    }
    if let SwitchTarget::Go(d) = &it.target {
        return match d {
            Destination::Screen(_) | Destination::AdvancedSearch => SwitchGroup::Screens,
            Destination::SettingsPage(_) | Destination::SettingsSection(..) => {
                SwitchGroup::Settings
            }
            Destination::Saved(_) => SwitchGroup::Saved,
            Destination::Panel(_) | Destination::Shortcut(_) => SwitchGroup::Plugins,
            Destination::Workspace => SwitchGroup::Workspaces,
            Destination::Search(_) => SwitchGroup::Search,
        };
    }
    match it.kind {
        SwitchKind::Icon(_) => SwitchGroup::Threads,
        SwitchKind::Channel | SwitchKind::PrivateChannel => SwitchGroup::Channels,
        SwitchKind::Thread | SwitchKind::File => SwitchGroup::Recent,
        SwitchKind::NewGroup => SwitchGroup::Actions,
        SwitchKind::Direct | SwitchKind::Group | SwitchKind::Person => SwitchGroup::People,
    }
}

/// The row's meta: a person's context, or the workspace and unread count.
fn meta(it: &SwitchItem, not_joined: &str, cx: &App) -> SharedString {
    let mut parts: Vec<String> = Vec::new();
    if !it.joined && !not_joined.is_empty() {
        parts.push(not_joined.to_string());
    }
    if !it.workspace_name.is_empty() {
        parts.push(it.workspace_name.to_string());
    }
    if let Some(context) = &it.context {
        parts.push(context.to_string());
    } else if it.mentions > 0 {
        parts.push(t!(cx, "switcher-unread-count", count = it.mentions).into_owned());
    } else if it.unread {
        parts.push(t!(cx, "switcher-unread").into_owned());
    }
    parts.join(" \u{b7} ").into()
}

/// The style of each matched range of a switcher label: bold, in the signal
/// text colour on the soft signal ground.
pub fn label_highlights(
    highlights: &[Range<usize>],
    tokens: &themes::ParlaTokens,
) -> Vec<(Range<usize>, HighlightStyle)> {
    let style = HighlightStyle {
        font_weight: Some(font_weight_bold()),
        color: Some(tokens.signal_text),
        background_color: Some(tokens.signal_soft),
        ..Default::default()
    };
    highlights.iter().map(|r| (r.clone(), style)).collect()
}

/// Byte ranges of `label` whose characters match `query`, in order. Empty when
/// nothing matches (the row would not be listed). Both sides are folded like a
/// people search ([`fold_into`]), so a letter whose plain spelling is longer
/// ("ß") or has no accent to drop ("Ł") still matches.
fn highlight_ranges(query: &str, label: &str) -> Vec<Range<usize>> {
    let mut folded = String::new();
    fold_into(&mut folded, query.trim());
    let mut wanted = folded.chars().peekable();
    let mut ranges: Vec<Range<usize>> = Vec::new();
    let mut plain = String::new();
    for (at, ch) in label.char_indices() {
        let end = at + ch.len_utf8();
        let mut utf8 = [0; 4];
        fold_into(&mut plain, ch.encode_utf8(&mut utf8));
        // An accent written on its own folds to nothing: it goes with its letter.
        if plain.is_empty() {
            if let Some(last) = ranges.last_mut().filter(|r| r.end == at) {
                last.end = end;
            }
            continue;
        }
        if wanted.peek().is_none() {
            break;
        }
        let mut hit = false;
        for c in plain.chars() {
            if wanted.peek() == Some(&c) {
                wanted.next();
                hit = true;
            }
        }
        if !hit {
            continue;
        }
        match ranges.last_mut() {
            Some(last) if last.end == at => last.end = end,
            _ => ranges.push(at..end),
        }
    }
    if wanted.peek().is_some() {
        Vec::new()
    } else {
        ranges
    }
}

type PasteHandler =
    std::rc::Rc<dyn Fn(String, &mut gpui::Window, &mut App) -> crate::picker::PasteOutcome>;

pub struct SwitchDelegate {
    items: Vec<SwitchItem>,
    /// What the provider found for the query, not already in `items`.
    found: Vec<SwitchItem>,
    /// People the provider found for `people_asked`.
    found_people: Vec<SwitchItem>,
    /// The last people search the provider answered, and whether it failed.
    people_asked: String,
    people_failed: bool,
    /// What the matches were computed for, as a people search asks it.
    people_query: String,
    recent: Vec<RecentKey>,
    matches: Vec<SwitchItem>,
    /// How many matches each section holds, in [`SwitchGroup`] order.
    group_counts: [usize; GROUPS],
    /// Where the "Search messages for" row goes; `None` offers none.
    search: Option<WorkspaceKey>,
    chosen: Option<SwitchItem>,
    /// The host can open a choice in a new pane.
    splits: bool,
    /// The choice was made for a new pane.
    in_split: bool,
    /// The query the matches were computed for is empty.
    query_empty: bool,
    on_paste: Option<PasteHandler>,
    scope: SwitchScope,
    /// The mark of a channel the user is not in, built with the matches (not
    /// per row per frame).
    not_joined: SharedString,
}

impl SwitchDelegate {
    /// `items` lists the active workspace first; `recent` is newest first.
    pub fn new(items: Vec<SwitchItem>, recent: Vec<RecentKey>) -> Self {
        let mut d = Self {
            items,
            found: Vec::new(),
            found_people: Vec::new(),
            people_asked: String::new(),
            people_failed: false,
            people_query: String::new(),
            recent,
            matches: Vec::new(),
            group_counts: [0; GROUPS],
            search: None,
            chosen: None,
            splits: false,
            in_split: false,
            query_empty: true,
            on_paste: None,
            scope: SwitchScope::All,
            not_joined: SharedString::default(),
        };
        d.refresh("");
        d
    }

    pub fn with_scope(mut self, scope: SwitchScope) -> Self {
        self.scope = scope;
        self
    }

    /// A non-empty query ends with "Search messages for <query>", opened in
    /// `workspace`.
    pub fn with_search_row(mut self, workspace: WorkspaceKey) -> Self {
        self.search = Some(workspace);
        self
    }

    /// Everything the switcher matches against.
    #[doc(hidden)]
    pub fn items(&self) -> &[SwitchItem] {
        &self.items
    }

    pub fn scope(&self) -> SwitchScope {
        self.scope
    }

    pub fn with_paste_handler(mut self, f: PasteHandler) -> Self {
        self.on_paste = Some(f);
        self
    }

    fn refresh(&mut self, query: &str) {
        self.query_empty = query.is_empty();
        // "@" first narrows the full switcher to people (board Search).
        let (query, people_only) = match query.strip_prefix('@') {
            Some(rest) if self.scope == SwitchScope::All => (rest, true),
            _ => (query, false),
        };
        self.people_query = people_query(query).to_string();
        let mut ranked: Vec<(i64, SwitchItem)> = scored(&self.items, query, &self.recent)
            .into_iter()
            .filter(|&(_, i)| !people_only || is_person(&self.items[i]))
            // With nothing typed, a destination shows only once opened.
            .filter(|&(_, i)| {
                let it = &self.items[i];
                !query.trim().is_empty()
                    || !matches!(it.kind, SwitchKind::Icon(_))
                    || self
                        .recent
                        .iter()
                        .any(|(w, t)| *w == it.workspace && *t == it.target)
            })
            .take(MAX_MATCHES)
            .map(|(score, i)| (score, self.items[i].clone()))
            .collect();
        // People the provider found join the rest by how well they match. One
        // it found by something not known here counts for its own query only.
        let mut people = PersonQuery::new(query);
        let asked = if people.is_empty() { 0 } else { MAX_MATCHES };
        for f in self.found_people.iter().take(asked) {
            let tier = match person_hit(f, &mut people) {
                Some(hit) => hit.tier,
                None if self.people_asked == self.people_query => PersonTier::Other,
                None => continue,
            };
            if ranked
                .iter()
                .any(|(_, it)| it.workspace == f.workspace && it.target == f.target)
            {
                continue;
            }
            let score = person_score(tier, query.trim());
            let at = ranked.partition_point(|(s, _)| *s >= score);
            ranked.insert(at, (score, f.clone()));
        }
        ranked.truncate(MAX_MATCHES);
        let mut matches: Vec<SwitchItem> = ranked.into_iter().map(|(_, it)| it).collect();
        // Found channels follow what the user is in, and go ahead of a
        // destination that matches worse than the channel's name.
        let room = MAX_MATCHES.saturating_sub(matches.len());
        if !people_only {
            for i in rank(&self.found, query, &[]).into_iter().take(room) {
                let found = self.found[i].clone();
                let score = fuzzy_score(query.trim(), &found.label);
                let at = matches
                    .iter()
                    .position(|m| {
                        matches!(m.kind, SwitchKind::Icon(_))
                            && fuzzy_score(query.trim(), &m.label) < score
                    })
                    .unwrap_or(matches.len());
                matches.insert(at, found);
            }
        }
        // How a row sorts inside People: best match first, the scattered
        // letters last. Other sections keep the ranking.
        let mut exact = false;
        let mut matches: Vec<(usize, SwitchItem)> = matches
            .into_iter()
            .map(|mut it| {
                it.group = group_for(&it, &self.recent);
                it.highlights = highlight_ranges(query, it.label.as_ref());
                let hit = is_person(&it)
                    .then(|| person_hit(&it, &mut people))
                    .flatten();
                exact |= hit.is_some_and(|h| h.tier == PersonTier::Exact);
                let place = match hit.map(|h| h.tier) {
                    _ if it.group != SwitchGroup::People => 0,
                    Some(PersonTier::Exact) => 0,
                    Some(PersonTier::NamePrefix) => 1,
                    Some(PersonTier::WordPrefix) => 2,
                    Some(PersonTier::Other) => 3,
                    None => 4,
                };
                // Say why the person is listed when the name does not.
                if let Some(field) = hit.and_then(|h| h.field) {
                    it.context = Some(cut_field(field));
                    it.highlights = Vec::new();
                }
                (place, it)
            })
            .collect();
        // Group first, keeping the ranking inside each section. A person
        // named exactly like the query leads whatever else matches.
        let destination = matches.iter().any(|(_, it)| it.group.is_destination());
        if !query.trim().is_empty() && (exact || destination) {
            let mut first = [usize::MAX; GROUPS];
            for (at, (_, it)) in matches.iter().enumerate() {
                let slot = &mut first[it.group.index()];
                *slot = (*slot).min(at);
            }
            matches.sort_by_key(|(place, it)| {
                (
                    it.group != SwitchGroup::Actions,
                    first[it.group.index()],
                    it.group.order(),
                    *place,
                )
            });
        } else {
            matches.sort_by_key(|(place, it)| (it.group.order(), *place));
        }
        let matches: Vec<SwitchItem> = matches.into_iter().map(|(_, it)| it).collect();
        self.group_counts = [0; GROUPS];
        for it in &matches {
            self.group_counts[it.group.index()] += 1;
        }
        self.matches = matches;
    }

    /// Colors each row's leading icon or avatar.
    fn leading(
        &self,
        it: &SwitchItem,
        selected: bool,
        i: usize,
        theme: &themes::Theme,
        colors: &themes::ThemeColors,
        tokens: &themes::ParlaTokens,
    ) -> AnyElement {
        let color = if selected {
            tokens.accent_soft_text
        } else {
            tokens.text_subtle
        };
        match it.kind {
            SwitchKind::Icon(icon) => Icon::new(icon)
                .size(ICON_SIZE_MD)
                .color(color)
                .into_any_element(),
            SwitchKind::Channel => Icon::new(IconName::Hash)
                .size(ICON_SIZE_MD)
                .color(color)
                .into_any_element(),
            SwitchKind::PrivateChannel => Icon::new(IconName::Lock)
                .size(ICON_SIZE_MD)
                .color(color)
                .into_any_element(),
            SwitchKind::Group | SwitchKind::NewGroup => Icon::new(IconName::Users)
                .size(ICON_SIZE_MD)
                .color(color)
                .into_any_element(),
            SwitchKind::Thread => div()
                .debug_selector(move || format!("switcher-thread-{i}"))
                .child(Icon::new(IconName::Threads).size(ICON_SIZE_MD).color(color))
                .into_any_element(),
            SwitchKind::File => div()
                .debug_selector(move || format!("switcher-file-{i}"))
                .child(Icon::new(IconName::File).size(ICON_SIZE_MD).color(color))
                .into_any_element(),
            SwitchKind::Person | SwitchKind::Direct => {
                let initials = if it.initials.is_empty() {
                    crate::badge::initials(it.label.as_ref()).into()
                } else {
                    it.initials.clone()
                };
                crate::message_row::avatar_with_presence(
                    it.label.as_ref(),
                    initials,
                    theme,
                    LAYOUT_AVATAR_XS,
                    it.presence,
                    (("switcher-avatar", i), colors.elevated_surface_background),
                    it.avatar.as_ref(),
                )
                .debug_selector(move || format!("switcher-avatar-{i}"))
                .into_any_element()
            }
        }
    }

    /// The label with the query's matches marked (bold on the soft signal
    /// ground). One text run with styled ranges, so a long label ends in an
    /// ellipsis like a plain one.
    fn label(&self, it: &SwitchItem, tokens: &themes::ParlaTokens) -> AnyElement {
        if it.highlights.is_empty() {
            return div().ellipsize().child(it.label.clone()).into_any_element();
        }
        div()
            .ellipsize()
            .child(
                StyledText::new(it.label.clone())
                    .with_highlights(label_highlights(&it.highlights, tokens)),
            )
            .into_any_element()
    }

    /// Channels the provider found for the query (not in `items`); replaces
    /// what the last search found.
    pub fn set_found(&mut self, mut found: Vec<SwitchItem>) {
        found.retain(|f| {
            !self
                .items
                .iter()
                .any(|i| i.workspace == f.workspace && i.target == f.target)
        });
        self.found = found;
    }

    /// The provider's answer to the people search for `asked`: who it found,
    /// or `None` when it failed.
    pub fn set_found_people(&mut self, asked: &str, found: Option<Vec<SwitchItem>>) {
        self.people_asked = people_query(asked).to_string();
        self.people_failed = found.is_none();
        self.found_people = found.unwrap_or_default();
    }

    /// Offers opening a choice in a new pane (`picker::ConfirmInSplit`).
    pub fn with_split(mut self) -> Self {
        self.splits = true;
        self
    }

    /// Whether the chosen item was asked for in a new pane.
    pub fn in_split(&self) -> bool {
        self.in_split
    }

    /// The item the user confirmed.
    pub fn chosen(&self) -> Option<&SwitchItem> {
        self.chosen.as_ref()
    }
}

impl PickerDelegate for SwitchDelegate {
    type Item = SwitchItem;
    fn rises(&self) -> bool {
        true
    }

    fn footer_hints(&self, cx: &App) -> Vec<(&'static str, String)> {
        if self.scope != SwitchScope::All {
            return Vec::new();
        }
        vec![
            ("@", t!(cx, "switcher-hint-people").into_owned()),
            (">", t!(cx, "switcher-hint-commands").into_owned()),
        ]
    }

    fn update_matches(&mut self, query: &str, cx: &mut App) {
        let mark = t!(cx, "switcher-not-joined");
        if self.not_joined != mark.as_ref() {
            self.not_joined = mark.into_owned().into();
        }
        self.refresh(query);
        let typed = query.trim();
        if !typed.is_empty()
            && self.scope == SwitchScope::All
            && let Some(workspace) = self.search.clone()
        {
            let label = t!(cx, "switcher-search-messages", query = typed).into_owned();
            let mut row = destination_item(
                workspace,
                SharedString::default(),
                SwitchTarget::Go(Destination::Search(typed.to_string().into())),
                label,
                IconName::Search,
                None,
                "",
            );
            row.group = SwitchGroup::Search;
            self.matches.push(row);
        }
        let not_joined = self.not_joined.clone();
        for it in &mut self.matches {
            it.meta = meta(it, &not_joined, cx);
        }
    }

    fn status(&self, cx: &App) -> Option<SharedString> {
        (self.people_failed && self.people_asked == self.people_query)
            .then(|| t!(cx, "search-remote-error-server").into_owned().into())
    }

    fn matches(&self) -> &[SwitchItem] {
        &self.matches
    }

    fn render_group(&self, i: usize, cx: &mut App) -> Option<AnyElement> {
        let it = self.matches.get(i)?;
        if matches!(it.group, SwitchGroup::Actions | SwitchGroup::Search)
            || (i > 0 && self.matches[i - 1].group == it.group)
        {
            return None;
        }
        let tokens = themes::parla_tokens(cx.theme());
        let label: SharedString = match it.group {
            SwitchGroup::Channels => t!(cx, "switcher-group-channels"),
            SwitchGroup::People => t!(cx, "switcher-group-people"),
            SwitchGroup::Recent => t!(cx, "switcher-group-recent"),
            SwitchGroup::Screens => t!(cx, "switcher-group-screens"),
            SwitchGroup::Settings => t!(cx, "switcher-group-settings"),
            SwitchGroup::Threads => t!(cx, "switcher-group-threads"),
            SwitchGroup::Saved => t!(cx, "switcher-group-saved"),
            SwitchGroup::Plugins => t!(cx, "switcher-group-plugins"),
            SwitchGroup::Workspaces => t!(cx, "switcher-group-workspaces"),
            SwitchGroup::Actions | SwitchGroup::Search => return None,
        }
        .into_owned()
        .to_uppercase()
        .into();
        let group_ix = it.group.index();
        let count = self.group_counts[group_ix];
        Some(
            div()
                .debug_selector(move || format!("switcher-group-{group_ix}"))
                .flex()
                .items_center()
                .justify_between()
                .pt(SPACE_5)
                .px(SPACE_7)
                .pb(SPACE_3)
                .text_size(font_size_2xs())
                .font_weight(font_weight_semibold())
                .text_color(tokens.text_subtle)
                .child(label)
                .child(
                    div()
                        .font_weight(font_weight_medium())
                        .child(count.to_string()),
                )
                .into_any_element(),
        )
    }

    fn render_item(&self, i: usize, selected: bool, cx: &mut App) -> AnyElement {
        let theme = cx.theme().clone();
        let colors = *theme.colors();
        let tokens = themes::parla_tokens(&theme);
        let Some(it) = self.matches.get(i) else {
            return div().into_any_element();
        };
        let name = div()
            .flex()
            .items_center()
            .gap(SPACE_4)
            .min_w_0()
            .text_size(font_size_md())
            .when(selected, |d| d.text_color(tokens.accent_soft_text))
            .child(self.leading(it, selected, i, &theme, &colors, &tokens))
            .child(
                div()
                    .debug_selector(move || format!("switcher-label-{i}"))
                    .ellipsize()
                    .child(self.label(it, &tokens)),
            );
        let mut side = div()
            .flex_none()
            .text_size(font_size_xs())
            .text_color(tokens.text_subtle);
        if !it.joined {
            side = side.debug_selector(move || format!("switcher-not-joined-{i}"));
        }
        // The selected row ends with the key that opens it (board `.kbd` ⏎).
        let side = div()
            .flex()
            .flex_none()
            .items_center()
            .gap(SPACE_4)
            .child(side.child(it.meta.clone()))
            .when(selected, |d| {
                d.child(
                    crate::keycap::kbd(
                        crate::keycap::RETURN.into(),
                        colors.border,
                        colors.text_muted,
                        cx,
                    )
                    .debug_selector(move || format!("switcher-enter-{i}")),
                )
            });
        div()
            .debug_selector(move || format!("switcher-row-{i}"))
            .flex()
            .items_center()
            .justify_between()
            .gap(SPACE_5)
            .h(themes::metrics::text_rows(
                SPACE_9,
                &[themes::metrics::font_size_md()],
            ))
            .child(name)
            .child(side)
            .into_any_element()
    }

    /// An empty query opens on the first person or channel, not on the
    /// leading "message several people" action.
    fn initial_selected(&self) -> usize {
        let action_first = self
            .matches
            .first()
            .is_some_and(|it| it.target == SwitchTarget::NewGroup);
        usize::from(action_first && self.query_empty && self.matches.len() > 1)
    }

    fn confirm(&mut self, i: usize, _cx: &mut App) {
        self.chosen = self.matches.get(i).cloned();
        self.in_split = false;
    }

    fn confirm_in_split(&mut self, i: usize, cx: &mut App) -> bool {
        if self.splits {
            self.confirm(i, cx);
            self.in_split = true;
        }
        self.splits
    }

    fn placeholder(&self, cx: &App) -> String {
        match self.scope {
            SwitchScope::All => t!(cx, "switcher-placeholder"),
            SwitchScope::Compose => t!(cx, "switcher-placeholder-compose"),
            SwitchScope::Channels => t!(cx, "switcher-placeholder-channels"),
            SwitchScope::People => t!(cx, "switcher-placeholder-people"),
        }
        .into_owned()
    }

    fn empty_text(&self, cx: &App) -> String {
        match self.scope {
            SwitchScope::All | SwitchScope::Compose => t!(cx, "switcher-empty"),
            SwitchScope::Channels => t!(cx, "switcher-empty-channels"),
            SwitchScope::People => t!(cx, "switcher-empty-people"),
        }
        .into_owned()
    }

    fn paste(
        &mut self,
        text: &str,
        window: &mut Window,
        cx: &mut App,
    ) -> crate::picker::PasteOutcome {
        if let Some(f) = &self.on_paste {
            f(text.to_string(), window, cx)
        } else {
            crate::picker::PasteOutcome::Insert
        }
    }
}

pub type QuickSwitcher = Picker<SwitchDelegate>;
