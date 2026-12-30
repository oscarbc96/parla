//! Search panel: a keyboard-first query field over the workspace's local
//! message index (so it works offline), with debounced queries and hits that
//! show the conversation, author, time and a highlighted snippet.

use std::collections::HashSet;
use std::ops::Range;
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use domain::{
    ConversationId, ConversationKind, Member, Message, MessageId, PersonQuery, PersonTier,
    SearchSort, UserId, WorkspaceState,
};
use gpui::{
    App, Context, Entity, EventEmitter, FocusHandle, Focusable, HighlightStyle, IntoElement,
    KeyDownEvent, Render, ScrollHandle, SharedString, StyledText, Subscription, Task, Window,
    actions, div, prelude::*,
};
use i18n::{Localizer, Translate as _};
use jiff::civil::Date;
use themes::metrics::{
    SPACE_1, SPACE_2, SPACE_3, SPACE_4, SPACE_5, SPACE_6, SPACE_7, SPACE_10, font_size_2xs,
    font_size_lg, font_size_md, font_size_sm, font_size_xs, font_weight_bold, font_weight_medium,
    font_weight_semibold, radius_md,
};
use themes::{ActiveTheme, parla_tokens};

use crate::icon::{Icon, IconName};
use crate::message_row::PreviewLine;
use crate::search_pills::{Pill, PillText, joins_next_word, next_pill};
use crate::text_input::{
    Backspace, Copy as CopyText, Delete, Left, Paste, Right, TextInput, TextInputEvent,
};

actions!(workspace, [Search]);

/// The success mark of the preview's "Copy link" button.
const COPY_LINK: &str = "search-copy-link";

/// The mark's key names the link, so it stays with the hit it copied.
fn copy_link_key(url: &str) -> String {
    format!("{COPY_LINK}:{url}")
}

/// How long typing must pause before the index is queried.
pub const DEBOUNCE: Duration = Duration::from_millis(250);

/// Key context of the panel.
pub const KEY_CONTEXT: &str = "SearchPanel";

/// What a search looks for.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SearchScope {
    #[default]
    Messages,
    Files,
    People,
    Conversations,
}

impl SearchScope {
    /// Whether its hits are messages, which a sort can order by time.
    pub fn sortable(self) -> bool {
        matches!(self, SearchScope::Messages | SearchScope::Files)
    }

    pub const ALL: [SearchScope; 4] = [
        SearchScope::Messages,
        SearchScope::Files,
        SearchScope::People,
        SearchScope::Conversations,
    ];

    fn label(self, l: &Localizer) -> String {
        match self {
            SearchScope::Messages => t!(l, "search-scope-messages").into_owned(),
            SearchScope::Files => t!(l, "search-scope-files").into_owned(),
            SearchScope::People => t!(l, "search-scope-people").into_owned(),
            SearchScope::Conversations => t!(l, "search-scope-conversations").into_owned(),
        }
    }
}

/// What choosing a row opens.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SearchTarget {
    /// A message (also a file hit: the message that carries the file).
    Message(MessageId),
    Conversation(ConversationId),
    Person(UserId),
}

/// One hit, already resolved to display text by the session.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SearchRow {
    pub target: SearchTarget,
    pub conversation: SharedString,
    pub author: SharedString,
    pub time: SharedString,
    pub snippet: SharedString,
}

impl SearchRow {
    /// A message hit.
    pub fn message(
        id: MessageId,
        conversation: impl Into<SharedString>,
        author: impl Into<SharedString>,
        time: impl Into<SharedString>,
        snippet: impl Into<SharedString>,
    ) -> Self {
        Self {
            target: SearchTarget::Message(id),
            conversation: conversation.into(),
            author: author.into(),
            time: time.into(),
            snippet: snippet.into(),
        }
    }
}

/// A person's row, best match first: how well `query` matches (last when it
/// does not) and the name. The field that matched shows under the name when
/// the name alone does not explain the row.
fn person_row(
    m: &Member,
    state: &WorkspaceState,
    query: &mut PersonQuery,
    now: i64,
) -> ((Option<PersonTier>, SharedString), SearchRow) {
    let text = domain::person_text(m, state.profiles.get(&m.id), now);
    let name: SharedString = crate::sidebar::best_name(m)
        .map(|n| n.to_string().into())
        .unwrap_or_default();
    let hit = query.find(&text);
    let (author, snippet) = match hit.and_then(|h| h.field) {
        Some(field) => (name.clone(), field.to_string().into()),
        None => (SharedString::default(), name.clone()),
    };
    let row = SearchRow {
        target: SearchTarget::Person(m.id.clone()),
        conversation: SharedString::default(),
        author,
        time: SharedString::default(),
        snippet,
    };
    ((hit.map(|h| h.tier), name), row)
}

fn sort_people(rows: &mut [((Option<PersonTier>, SharedString), SearchRow)]) {
    rows.sort_by(|((a, a_name), _), ((b, b_name), _)| {
        (a.is_none(), a, a_name).cmp(&(b.is_none(), b, b_name))
    });
}

/// The loaded people `query` finds, best first (`now` in unix seconds).
pub fn people_rows(state: &WorkspaceState, query: &str, now: i64) -> Vec<SearchRow> {
    let mut query = PersonQuery::new(query);
    let mut rows: Vec<_> = state
        .members
        .values()
        .filter(|m| !m.deleted)
        .map(|m| person_row(m, state, &mut query, now))
        .filter(|((tier, _), _)| tier.is_some())
        .collect();
    sort_people(&mut rows);
    rows.into_iter().map(|(_, row)| row).collect()
}

/// The People tab's one list, best first: the people `listed` for `query` and
/// those the provider `found` that are not among them.
pub fn merge_people_rows(
    state: &WorkspaceState,
    listed: &[SearchRow],
    found: &[Member],
    query: &str,
    now: i64,
) -> Vec<SearchRow> {
    let mut query = PersonQuery::new(query);
    let mut seen = HashSet::new();
    let listed = listed.iter().filter_map(|row| match &row.target {
        SearchTarget::Person(id) => state.members.get(id).cloned(),
        _ => None,
    });
    let found = found.iter().filter_map(|m| domain::found_person(state, m));
    // What the service sent first: it may carry what the directory lacks.
    let mut rows: Vec<_> = found
        .chain(listed)
        .filter(|m| seen.insert(m.id.clone()))
        .map(|m| person_row(&m, state, &mut query, now))
        .collect();
    sort_people(&mut rows);
    rows.into_iter().map(|(_, row)| row).collect()
}

/// The latest hits and the query they answer.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SearchResults {
    pub query: Arc<str>,
    pub scope: SearchScope,
    /// Answers from the device (shown at once).
    pub rows: Vec<SearchRow>,
    /// Answers from the provider's server, shown below `rows`.
    pub remote: Vec<SearchRow>,
    /// Filter names that matched nothing (`in:#x`), dropped from the query.
    pub warnings: Vec<String>,
    /// The server has more to give ([`SearchSource::more`]).
    pub more: bool,
    /// The server could not answer; `rows` are still valid.
    pub remote_error: bool,
    /// Loading a further page failed; the loaded hits are kept and
    /// "Show more results" tries again.
    pub more_error: bool,
    /// The connection is down, so only the device was searched.
    pub offline: bool,
    /// The server has not answered yet.
    pub pending: bool,
}

/// What the panel needs from the session, so `components` does not depend on `parla`.
pub trait SearchSource {
    /// Starts a search; the answer shows up in [`Self::search_results`] and notifies.
    /// A blank query clears the results and never reaches the server. `sort`
    /// is the order the user picked; the panel orders what is loaded itself.
    fn search(&mut self, scope: SearchScope, input: String, sort: SearchSort, cx: &mut App);
    /// The values the `in:` and `from:` selects offer (see
    /// [`workspace_choices`]); the other filters are the panel's own.
    fn filter_choices(&self, _prefix: &str) -> Vec<FilterChoice> {
        Vec::new()
    }
    /// The orders the provider's server applies to message search; with any
    /// other the panel says it sorted only the loaded hits.
    fn server_sorts(&self) -> &[SearchSort] {
        &[]
    }
    /// Asks the server for the next page of the current search.
    fn more(&mut self, _cx: &mut App) {}
    fn search_results(&self) -> &SearchResults;
    /// Whether the provider can search on its server (shows the scope tabs).
    fn remote_search(&self) -> bool {
        false
    }
    fn provider_name(&self) -> &str {
        "provider"
    }
    /// Whether results are also kept on this device. Without it the offline
    /// and failure notes do not say they show stored results.
    fn local_index(&self) -> bool {
        true
    }
    /// The messages around hit `id`, the hit included, oldest first (at most
    /// [`CONTEXT_AROUND`] on each side); empty while they are not known.
    fn context(&self, _id: &MessageId, _cx: &App) -> Vec<PreviewLine> {
        Vec::new()
    }
    /// The selected hit changed to `id` (`None`: not a message): reads its
    /// context unless known, dropping any read for the hit before. The
    /// answer notifies.
    fn load_context(&mut self, _id: Option<MessageId>, _cx: &mut App) {}
    /// The provider's web link to message `id` ("Copy link" in the context
    /// pane); `None` hides the button.
    fn message_link(&self, _id: &MessageId) -> Option<String> {
        None
    }
    /// The queries the user opened a hit with, most recent first (at most
    /// `store::RECENT_SEARCH_CAP`), shown while the field is blank.
    fn recent_searches(&self) -> &[Arc<str>] {
        &[]
    }
    /// The user opened a hit found with `query`: remembers it (the newest
    /// first, no duplicates) and notifies.
    fn remember_search(&mut self, _query: &str, _cx: &mut App) {}
    /// Forgets every recent search and notifies.
    fn clear_recent_searches(&mut self, _cx: &mut App) {}
}

/// Width of the "In context" pane when `avail` is free right of the sidebar
/// (the timeline, the hits and the pane share it), or `None` to hide it: the
/// pane takes only what the timeline can spare above
/// `LAYOUT_TIMELINE_MIN`, so it yields before the timeline does.
pub fn search_context_width(avail: gpui::Pixels) -> Option<gpui::Pixels> {
    use themes::metrics::{LAYOUT_CONTEXT_PANE_MIN, LAYOUT_TIMELINE_MIN, layout_detail_panel};
    let spare = avail - layout_detail_panel() - LAYOUT_TIMELINE_MIN;
    (spare >= LAYOUT_CONTEXT_PANE_MIN).then(|| spare.min(layout_detail_panel()))
}

/// Messages shown on each side of a hit in the context pane.
pub const CONTEXT_AROUND: usize = 2;

/// The slice of `msgs` (oldest first) around `id`: at most
/// [`CONTEXT_AROUND`] on each side, or `None` when `id` is not among them.
pub fn context_around<'a>(msgs: &'a [Message], id: &MessageId) -> Option<&'a [Message]> {
    let i = msgs.iter().position(|m| m.id == *id)?;
    Some(&msgs[i.saturating_sub(CONTEXT_AROUND)..(i + CONTEXT_AROUND + 1).min(msgs.len())])
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SearchPanelEvent {
    /// The user chose a hit: show its conversation scrolled to the message.
    Open(MessageId),
    /// The user chose a conversation.
    OpenConversation(ConversationId),
    /// The user chose a person.
    OpenPerson(UserId),
    /// ⌥-click or middle click on a conversation or message hit
    /// ([`SearchPanel::set_split_clicks`]): the host opens it in a new pane.
    OpenInSplit(SearchTarget),
    Close,
}

fn norm(w: &str) -> String {
    let mut folded = String::new();
    domain::fold_into(&mut folded, w);
    folded.retain(char::is_alphanumeric);
    folded
}

/// Replaces `@<id>` tokens of a snippet with `@<name>` when `name` knows the id.
pub fn resolve_user_ids(snippet: &str, name: impl Fn(&str) -> Option<String>) -> String {
    let mut out = String::with_capacity(snippet.len());
    let mut prev: Option<char> = None;
    let mut rest = snippet;
    while let Some(at) = rest.find('@') {
        let (head, tail) = rest.split_at(at);
        out.push_str(head);
        if let Some(c) = head.chars().next_back() {
            prev = Some(c);
        }
        let token_len = tail[1..]
            .find(|c: char| !c.is_ascii_alphanumeric())
            .unwrap_or(tail.len() - 1);
        let token = &tail[1..=token_len];
        let standalone = prev.is_none_or(|c| !c.is_alphanumeric());
        match name(token).filter(|_| standalone && token_len > 0) {
            Some(n) => {
                out.push('@');
                out.push_str(&n);
            }
            None => {
                out.push('@');
                out.push_str(token);
            }
        }
        prev = token.chars().next_back().or(Some('@'));
        rest = &tail[1 + token_len..];
    }
    out.push_str(rest);
    out
}

/// Byte ranges of the words of `snippet` that match a term of `query`
/// (case-insensitive; a trailing `*` on a term also matches longer words).
pub fn highlight_spans(snippet: &str, query: &str) -> Vec<Range<usize>> {
    let terms: Vec<(String, bool)> = query
        .split_whitespace()
        .filter_map(|tok| {
            let prefix = tok.ends_with('*');
            let n = norm(tok.trim_end_matches('*'));
            (!n.is_empty()).then_some((n, prefix))
        })
        .collect();
    if terms.is_empty() {
        return Vec::new();
    }
    let mut out = Vec::new();
    let mut start: Option<usize> = None;
    let flush = |from: usize, to: usize, out: &mut Vec<Range<usize>>| {
        let word = &snippet[from..to];
        let lead = word
            .char_indices()
            .find(|(_, c)| c.is_alphanumeric())
            .map(|(i, _)| i);
        let trail = word
            .char_indices()
            .rev()
            .find(|(_, c)| c.is_alphanumeric())
            .map(|(i, c)| i + c.len_utf8());
        let (Some(l), Some(r)) = (lead, trail) else {
            return;
        };
        let n = norm(word);
        if terms
            .iter()
            .any(|(t, prefix)| n == *t || (*prefix && n.starts_with(t.as_str())))
        {
            out.push(from + l..from + r);
        }
    };
    for (i, c) in snippet.char_indices() {
        match (c.is_whitespace(), start) {
            (false, None) => start = Some(i),
            (true, Some(s)) => {
                flush(s, i, &mut out);
                start = None;
            }
            _ => {}
        }
    }
    if let Some(s) = start {
        flush(s, snippet.len(), &mut out);
    }
    out
}

/// The words of a sort in the sort menu.
fn sort_label(sort: SearchSort, l: &Localizer) -> String {
    match sort {
        SearchSort::Relevant => t!(l, "search-sort-relevant").into_owned(),
        SearchSort::Newest => t!(l, "search-sort-newest").into_owned(),
        SearchSort::Oldest => t!(l, "search-sort-oldest").into_owned(),
    }
}

/// The debug selector suffix of a sort's menu row.
fn sort_key(sort: SearchSort) -> &'static str {
    match sort {
        SearchSort::Relevant => "relevant",
        SearchSort::Newest => "newest",
        SearchSort::Oldest => "oldest",
    }
}

/// The hit at `at` of the device's rows followed by the server's.
fn row_at(r: &SearchResults, at: usize) -> Option<&SearchRow> {
    r.rows
        .get(at)
        .or_else(|| r.remote.get(at.checked_sub(r.rows.len())?))
}

/// The order hits are shown in, as indexes into the device's rows followed
/// by the server's: as they came for [`SearchSort::Relevant`] (the device's
/// rank, then the server's order), else every loaded hit by time. Hits
/// without a message time keep their place after the timed ones.
fn display_order(r: &SearchResults, sort: SearchSort) -> Vec<usize> {
    let mut order: Vec<usize> = (0..r.rows.len() + r.remote.len()).collect();
    if sort == SearchSort::Relevant {
        return order;
    }
    let time = |ix: usize| match &row_at(r, ix)?.target {
        SearchTarget::Message(id) => Some(&id.ts),
        _ => None,
    };
    // Stable: equal times keep the order they came in.
    order.sort_by(|&a, &b| match (time(a), time(b)) {
        (Some(a), Some(b)) if sort == SearchSort::Oldest => a.cmp(b),
        (Some(a), Some(b)) => b.cmp(a),
        (Some(_), None) => std::cmp::Ordering::Less,
        (None, Some(_)) => std::cmp::Ordering::Greater,
        (None, None) => std::cmp::Ordering::Equal,
    });
    order
}

/// The filter row under the field (board Search): each button opens a
/// searchable select of the values of one query filter.
pub const FILTERS: [(&str, IconName); 5] = [
    ("in:", IconName::Hash),
    ("from:", IconName::User),
    ("before:", IconName::Calendar),
    ("after:", IconName::Calendar),
    ("has:", IconName::Paperclip),
];

/// One value a filter's select offers.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FilterChoice {
    /// What goes after the prefix, unquoted (`#general`, `@ana`).
    pub value: SharedString,
    pub label: SharedString,
}

impl FilterChoice {
    pub fn new(value: impl Into<SharedString>, label: impl Into<SharedString>) -> Self {
        Self {
            value: value.into(),
            label: label.into(),
        }
    }
}

/// The conversations (`in:`) or people (`from:`) of `state`, by label.
pub fn workspace_choices(state: &WorkspaceState, prefix: &str) -> Vec<FilterChoice> {
    let name = |u: &UserId| {
        let m = state.members.get(u)?;
        let value = if m.handle.is_empty() {
            &m.display_name
        } else {
            &m.handle
        };
        Some((format!("@{value}"), m.display_name.to_string()))
    };
    let mut out: Vec<FilterChoice> = match prefix {
        "in:" => state
            .conversations
            .values()
            .filter_map(|c| match c.kind {
                ConversationKind::Channel | ConversationKind::PrivateChannel => {
                    let v = format!("#{}", c.name);
                    Some(FilterChoice::new(v.clone(), v))
                }
                ConversationKind::Direct => {
                    let (value, label) = name(c.peer.as_ref()?)?;
                    Some(FilterChoice::new(value, format!("@{label}")))
                }
                _ => Some(FilterChoice::new(c.name.to_string(), c.name.to_string())),
            })
            .collect(),
        "from:" => state
            .members
            .keys()
            .filter_map(&name)
            .map(|(value, label)| FilterChoice::new(value, label))
            .collect(),
        _ => Vec::new(),
    };
    out.sort_by(|a, b| a.label.cmp(&b.label).then_with(|| a.value.cmp(&b.value)));
    out
}

/// Most rows a filter list draws; typing narrows to the rest.
const MAX_CHOICE_ROWS: usize = 50;

/// Whether the filter holds one value (a date bound), not a set.
fn single_valued(prefix: &str) -> bool {
    matches!(prefix, "before:" | "after:")
}

/// The raw value of `token` when it is a `prefix` filter (ASCII case ignored).
fn filter_value<'a>(token: &'a str, prefix: &str) -> Option<&'a str> {
    let head = token.get(..prefix.len())?;
    head.eq_ignore_ascii_case(prefix)
        .then(|| &token[prefix.len()..])
}

fn unquoted(v: &str) -> &str {
    let v = v.strip_prefix('"').unwrap_or(v);
    v.strip_suffix('"').unwrap_or(v)
}

/// The value of the first `prefix` filter of `query` (`in:#general` gives
/// `#general`; a bare `in:` gives ""), the prefix matched ignoring ASCII case.
pub fn query_filter<'a>(query: &'a str, prefix: &str) -> Option<&'a str> {
    domain::query_tokens(query)
        .into_iter()
        .find_map(|t| filter_value(t, prefix))
}

/// Every non-empty value of the `prefix` filters of `query`, unquoted.
pub fn filter_values<'a>(query: &'a str, prefix: &str) -> Vec<&'a str> {
    domain::query_tokens(query)
        .into_iter()
        .filter_map(|t| filter_value(t, prefix).map(unquoted))
        .filter(|v| !v.is_empty())
        .collect()
}

/// `query` without its `prefix` filters, words single spaced.
pub fn without_filter(query: &str, prefix: &str) -> String {
    domain::query_tokens(query)
        .into_iter()
        .filter(|t| filter_value(t, prefix).is_none())
        .collect::<Vec<_>>()
        .join(" ")
}

/// `query` with `value` of filter `prefix` added, or removed when it is there.
/// A date bound holds one value, so another one replaces it.
pub fn toggle_value(query: &str, prefix: &str, value: &str) -> String {
    let held = filter_values(query, prefix).contains(&value);
    let mut out: Vec<String> = domain::query_tokens(query)
        .into_iter()
        .filter(|t| match filter_value(t, prefix) {
            Some(v) => !(single_valued(prefix) || v.is_empty() || unquoted(v) == value),
            None => true,
        })
        .map(str::to_string)
        .collect();
    if !held {
        out.push(if value.contains(char::is_whitespace) {
            format!("{prefix}\"{value}\"")
        } else {
            format!("{prefix}{value}")
        });
    }
    out.join(" ")
}

/// The date ranges a `before:` or `after:` select offers, plus `typed` when
/// it is a date. Both bounds are exclusive.
fn date_choices(prefix: &str, today: Date, typed: &str, l: &Localizer) -> Vec<FilterChoice> {
    let back = |days: i64| today.checked_sub(jiff::Span::new().days(days)).ok();
    let year = Date::new(today.year(), 1, 1).ok();
    let ranges = if prefix == "after:" {
        [
            (t!(l, "search-date-today"), back(1)),
            (t!(l, "search-date-week"), back(7)),
            (t!(l, "search-date-month"), back(30)),
            (
                t!(l, "search-date-year"),
                year.and_then(|d| d.yesterday().ok()),
            ),
        ]
    } else {
        [
            (t!(l, "search-date-before-today"), Some(today)),
            (t!(l, "search-date-before-week"), back(7)),
            (t!(l, "search-date-before-month"), back(30)),
            (t!(l, "search-date-before-year"), year),
        ]
    };
    let typed = typed.trim().parse::<Date>().ok().map(|d| {
        let d = d.to_string();
        FilterChoice::new(d.clone(), d)
    });
    typed
        .into_iter()
        .chain(ranges.into_iter().filter_map(|(label, day)| {
            let day = day?.to_string();
            Some(FilterChoice::new(
                day.clone(),
                format!("{label} \u{b7} {day}"),
            ))
        }))
        .collect()
}

fn has_choices(l: &Localizer) -> Vec<FilterChoice> {
    [
        ("file", t!(l, "search-has-file")),
        ("link", t!(l, "search-has-link")),
        ("reaction", t!(l, "search-has-reaction")),
        ("pin", t!(l, "search-has-pin")),
    ]
    .into_iter()
    .map(|(v, label)| FilterChoice::new(v, label.into_owned()))
    .collect()
}

/// The open filter select.
struct FilterMenu {
    prefix: &'static str,
    /// The day it opened on (the date selects).
    today: Date,
    /// The month the calendar shows.
    month: (i16, i8),
    /// What it offers, read when it opens (never per frame).
    choices: Vec<FilterChoice>,
}

pub struct SearchPanel<S: SearchSource + 'static> {
    /// Keeps the selected hit in view when Up and Down move it.
    scroll: ScrollHandle,
    session: Entity<S>,
    /// The whole query: the pills' filters, then the text.
    query: String,
    /// The free text, as the field holds it.
    text: String,
    pills: Vec<Pill>,
    /// The pill the arrows are on; the caret stays in the field.
    pill_selection: Option<(usize, u64)>,
    pill_scroll: ScrollHandle,
    /// The next change of the text is a paste.
    pasted: bool,
    /// The last change seen was a composition: its commit may change no text.
    composing: bool,
    /// Around the calendar of a date select.
    calendar_focus: FocusHandle,
    scope: SearchScope,
    selected: usize,
    /// The hit the user moved the selection to: it stays selected when an
    /// answer reorders the list. `None`: the first one.
    picked: Option<SearchTarget>,
    /// Query whose results `selected` was last reset for.
    seen: Arc<str>,
    /// "Show more results" was activated and has not answered yet.
    more_requested: bool,
    /// The page asked for is loading (seen pending since the request).
    more_loading: bool,
    /// "Show more results": it keeps the keyboard focus while its page
    /// loads, and hands it to the field when the last page arrives.
    more_focus: FocusHandle,
    /// The last observed `more_error`, to act on its rising edge only.
    more_error_seen: bool,
    pending: Option<Task<()>>,
    /// The query field: caret, selection, IME and clipboard come from it.
    input: Entity<TextInput>,
    _input_sub: Subscription,
    /// The selected message hit and the lines around it, read on a data or
    /// selection change, never per frame.
    preview_for: Option<MessageId>,
    preview: Vec<PreviewLine>,
    preview_where: SharedString,
    /// The hit last reported to [`SearchSource::load_context`].
    asked: Option<Option<MessageId>>,
    /// Width of the context pane, `None` when the window has no room for it.
    context_width: Option<gpui::Pixels>,
    /// The context pane's last drawn width, for its slide out.
    context_last: gpui::Pixels,
    /// The provider's link to the hit in context (Copy link), read with it.
    preview_link: Option<String>,
    /// The user closed the context pane; it comes back for another hit.
    context_closed: bool,
    /// The open filter select, its search field and whether to focus it.
    menu: Option<FilterMenu>,
    menu_input: Entity<TextInput>,
    _menu_sub: Subscription,
    /// Drawn as a screen of its own: the hits take the width left.
    full: bool,
    /// The host opens hits in a new pane ([`SearchPanel::set_split_clicks`]).
    split_clicks: bool,
    /// The order picked in the sort menu.
    sort: SearchSort,
    /// The sort menu is open.
    sort_open: bool,
    /// The hits in the order shown (indexes into the device's rows, then
    /// the server's), rebuilt when the results or the sort change.
    order: Vec<usize>,
    /// The recent searches shown while the field is blank, with their
    /// display text and aria label, rebuilt when the source's list changes.
    recent: Vec<RecentRow>,
}

/// One row of the blank state's recent searches.
struct RecentRow {
    query: Arc<str>,
    label: SharedString,
    aria: SharedString,
}

impl<S: SearchSource + 'static> EventEmitter<SearchPanelEvent> for SearchPanel<S> {}

impl<S: SearchSource + 'static> SearchPanel<S> {
    pub fn new(session: Entity<S>, cx: &mut Context<Self>) -> Self {
        cx.observe(&session, |this, _, cx| {
            this.sync_recent(cx);
            this.reorder(cx);
            this.reveal_more_error(cx);
            this.settle_more(cx);
            this.sync_selection(cx);
            this.refresh_preview(cx);
            cx.notify();
        })
        .detach();
        let input = cx.new(|cx| {
            let mut i = TextInput::new(cx);
            i.set_single_line(true);
            // Down belongs to the hit list.
            i.set_intercept_down(true);
            i.paste_joins = Some(joins_next_word);
            i
        });
        let _input_sub = cx.subscribe(&input, |this, input, _: &TextInputEvent, cx| {
            this.on_text(&input, cx);
        });
        let menu_input = cx.new(|cx| {
            let mut i = TextInput::new(cx);
            i.set_single_line(true);
            i.set_intercept_down(true);
            i
        });
        let _menu_sub = cx.subscribe(&menu_input, |this, _, _: &TextInputEvent, cx| {
            this.refresh_date_choices(cx);
            cx.notify();
        });
        let mut this = Self {
            menu: None,
            menu_input,
            _menu_sub,
            full: false,
            split_clicks: false,
            session,
            query: String::new(),
            text: String::new(),
            pills: Vec::new(),
            pill_selection: None,
            pill_scroll: ScrollHandle::new(),
            pasted: false,
            composing: false,
            calendar_focus: cx.focus_handle(),
            scope: SearchScope::Messages,
            selected: 0,
            picked: None,
            seen: Arc::from(""),
            more_requested: false,
            more_loading: false,
            more_focus: cx.focus_handle().tab_stop(true),
            more_error_seen: false,
            pending: None,
            input,
            _input_sub,
            scroll: ScrollHandle::new(),
            preview_for: None,
            preview: Vec::new(),
            preview_where: SharedString::default(),
            asked: None,
            context_width: Some(themes::metrics::layout_detail_panel()),
            context_last: themes::metrics::layout_detail_panel(),
            preview_link: None,
            context_closed: false,
            sort: SearchSort::default(),
            sort_open: false,
            order: Vec::new(),
            recent: Vec::new(),
        };
        this.sync_recent(cx);
        this
    }

    /// Rebuilds the recent rows when the source's list differs (never per frame).
    fn sync_recent(&mut self, cx: &mut Context<Self>) {
        let src = self.session.read(cx).recent_searches();
        if src.len() == self.recent.len()
            && src.iter().zip(&self.recent).all(|(a, b)| *a == b.query)
        {
            return;
        }
        let l = cx.localizer();
        self.recent = src
            .iter()
            .map(|q| RecentRow {
                query: q.clone(),
                label: SharedString::from(q.to_string()),
                aria: t!(l, "search-recent-row", query = &**q).into_owned().into(),
            })
            .collect();
        self.selected = self.selected.min(self.recent.len().saturating_sub(1));
    }

    /// The recent searches shown while the field is blank, most recent first.
    pub fn recent(&self) -> Vec<Arc<str>> {
        self.recent.iter().map(|r| r.query.clone()).collect()
    }

    /// Whether the blank state lists recent searches (they take the place of
    /// the hits: Up, Down and Enter work on them).
    fn showing_recent(&self) -> bool {
        self.query.trim().is_empty() && !self.recent.is_empty()
    }

    /// Runs recent search `ix`: puts it in the field and searches at once.
    pub fn run_recent(&mut self, ix: usize, cx: &mut Context<Self>) {
        let Some(q) = self.recent.get(ix).map(|r| r.query.to_string()) else {
            return;
        };
        self.selected = 0;
        self.picked = None;
        self.set_query(q, cx);
        self.pending = None;
        self.fire(cx);
    }

    /// "Clear" in the recent searches header.
    pub fn clear_recent(&mut self, cx: &mut Context<Self>) {
        self.session.update(cx, |s, cx| {
            s.clear_recent_searches(cx);
            cx.notify();
        });
    }

    /// Remembers the current query: the user opened a hit it found.
    fn remember(&mut self, cx: &mut Context<Self>) {
        let q = self.query.trim().to_string();
        if !q.is_empty() {
            self.session.update(cx, |s, cx| s.remember_search(&q, cx));
        }
    }

    /// A panel whose field starts with `in:<target> ` (`#general`, `@ana`), so
    /// a search opened from a timeline stays in that conversation.
    pub fn in_conversation(session: Entity<S>, target: &str, cx: &mut Context<Self>) -> Self {
        let mut this = Self::new(session, cx);
        this.load(format!("in:{target} "), cx);
        this
    }

    /// Scopes offered: all four when the provider searches on its server,
    /// else messages on the device only.
    pub fn scopes(&self, cx: &App) -> Vec<SearchScope> {
        if self.session.read(cx).remote_search() {
            SearchScope::ALL.to_vec()
        } else {
            vec![SearchScope::Messages]
        }
    }

    pub fn scope(&self) -> SearchScope {
        self.scope
    }

    /// Switches the tab and searches again.
    pub fn set_scope(&mut self, scope: SearchScope, cx: &mut Context<Self>) {
        if self.scope == scope || !self.scopes(cx).contains(&scope) {
            return;
        }
        self.scope = scope;
        self.selected = 0;
        self.picked = None;
        self.sort_open = false;
        self.reorder(cx);
        self.refresh_preview(cx);
        self.schedule(cx);
        cx.notify();
    }

    /// Hits in selection order: the order shown (the sort applied to the
    /// loaded hits).
    pub fn hits(&self, cx: &App) -> Vec<SearchRow> {
        (0..self.hit_count(cx))
            .filter_map(|ix| self.hit_at(ix, cx))
            .collect()
    }

    fn hit_count(&self, cx: &App) -> usize {
        let r = self.session.read(cx).search_results();
        r.rows.len() + r.remote.len()
    }

    /// The hit at `ix` in selection order, without copying the others.
    fn hit_at(&self, ix: usize, cx: &App) -> Option<SearchRow> {
        let r = self.session.read(cx).search_results();
        let at = self.order.get(ix).copied().unwrap_or(ix);
        row_at(r, at).cloned()
    }

    /// The order picked in the sort menu.
    pub fn sort(&self) -> SearchSort {
        self.sort
    }

    /// Picks an order: the loaded hits are ordered at once and the search
    /// runs again, so the device and the server can answer in that order.
    pub fn set_sort(&mut self, sort: SearchSort, cx: &mut Context<Self>) {
        self.sort_open = false;
        if self.sort == sort {
            cx.notify();
            return;
        }
        self.sort = sort;
        self.selected = 0;
        self.picked = None;
        self.reorder(cx);
        self.refresh_preview(cx);
        self.pending = None;
        self.fire(cx);
        cx.notify();
    }

    /// The sort menu's button: opens or closes the menu.
    pub fn toggle_sort_menu(&mut self, cx: &mut Context<Self>) {
        self.sort_open = !self.sort_open;
        cx.notify();
    }

    /// The sort that applies to the current scope: people and
    /// conversations keep their order.
    fn effective_sort(&self) -> SearchSort {
        if self.scope.sortable() {
            self.sort
        } else {
            SearchSort::Relevant
        }
    }

    /// Rebuilds the shown order (results or sort changed; never per frame).
    fn reorder(&mut self, cx: &App) {
        let r = self.session.read(cx).search_results();
        self.order = display_order(r, self.effective_sort());
    }

    /// Notes shown under the field: offline, server failure, ignored filters.
    pub fn notes(&self, cx: &App) -> Vec<String> {
        let r = self.session.read(cx).search_results();
        let l = cx.localizer();
        let mut out = Vec::new();
        let local = self.session.read(cx).local_index();
        if r.offline {
            out.push(if local {
                t!(l, "search-offline-note").into_owned()
            } else {
                t!(l, "search-offline-note-server").into_owned()
            });
        } else if r.remote_error {
            out.push(if local {
                t!(l, "search-remote-error").into_owned()
            } else {
                t!(l, "search-remote-error-server").into_owned()
            });
        }
        if !r.warnings.is_empty() {
            let names = r.warnings.join(", ");
            out.push(t!(l, "search-warning-unknown", names = names.as_str()).into_owned());
        }
        // The server has more and does not apply this order itself: only
        // what is loaded is in order.
        let sort = self.effective_sort();
        let server = self.session.read(cx).server_sorts().contains(&sort);
        if self.scope.sortable() && r.more && !server {
            out.push(t!(l, "search-sort-within-loaded").into_owned());
        }
        out
    }

    /// The note above "Show more results" when loading a further page
    /// failed. It sits after the hits, so it is not one of [`notes`](Self::notes)
    /// and does not shift [`reveal_selected`](Self::reveal_selected)'s lead.
    pub fn more_note(&self, cx: &App) -> Option<String> {
        let r = self.session.read(cx).search_results();
        r.more_error
            .then(|| t!(cx, "search-more-error").into_owned())
    }

    /// "Show more results" was activated (click, Enter or Space).
    fn show_more(&mut self, cx: &mut Context<Self>) {
        // Pressed again while its page loads: that page is still coming.
        if self.loading_more(cx) {
            return;
        }
        // Remember it, so a failed page scrolls the note into view and the
        // button stays (with the focus) while the page loads.
        self.more_requested = true;
        self.more_loading = false;
        self.session.update(cx, |s, cx| s.more(cx));
    }

    /// Text in the field.
    pub fn query(&self) -> &str {
        &self.query
    }

    /// Index of the highlighted hit.
    pub fn selected(&self) -> usize {
        self.selected
    }

    /// Replaces the field text and schedules the search.
    pub fn set_query(&mut self, text: impl Into<String>, cx: &mut Context<Self>) {
        self.load(text.into(), cx);
        self.schedule(cx);
        // Results already held (a reopened panel) show in context at once.
        self.sync_selection(cx);
        self.refresh_preview(cx);
        cx.notify();
    }

    /// Shows `query` in the field: its filters as pills, the rest as text.
    fn load(&mut self, query: String, cx: &mut Context<Self>) {
        let mut rest = query.clone();
        let mut tokens = Vec::new();
        let mut replaced = false;
        while let Some((token, range)) = next_pill(&rest, true, None) {
            tokens.push(token.to_string());
            rest.replace_range(range, "");
        }
        self.query = query;
        self.pills.clear();
        for token in tokens.iter().rev() {
            replaced |= self.add_pill(token);
        }
        self.pill_selection = None;
        self.text = rest;
        // A replaced date bound must leave the query too.
        if replaced {
            self.query = self.composed();
        }
        let text = self.text.clone();
        self.input.update(cx, |i, cx| i.set_text(&text, cx));
        self.reveal_pill();
    }

    /// Adds a pill, unless it is there; a date bound holds one value. Whether
    /// it took the place of another.
    fn add_pill(&mut self, token: &str) -> bool {
        let pill = Pill::new(token);
        let had = self.pills.len();
        if single_valued(&pill.prefix) {
            self.pills.retain(|p| p.prefix != pill.prefix);
        }
        let replaced = self.pills.len() < had;
        if !self.pills.iter().any(|p| p.token == pill.token) {
            self.pills.push(pill);
        }
        replaced
    }

    #[doc(hidden)]
    pub fn input_for_test(&self) -> Entity<TextInput> {
        self.input.clone()
    }

    /// The text of the field changed: finished filters become pills.
    fn on_text(&mut self, input: &Entity<TextInput>, cx: &mut Context<Self>) {
        let platform = input.update(cx, |i, _| std::mem::take(&mut i.pasted));
        let pasted = std::mem::take(&mut self.pasted) || platform;
        let composing = input.read(cx).is_composing();
        let committed = std::mem::replace(&mut self.composing, composing) && !composing;
        if input.read(cx).text() == self.text && !committed {
            return;
        }
        self.pill_selection = None;
        let mut tokens = Vec::new();
        while !input.read(cx).is_composing() {
            let field = input.read(cx);
            let caret = Some(field.selection().head);
            let Some((token, range)) =
                next_pill(field.text(), pasted, caret).map(|(t, r)| (t.to_string(), r))
            else {
                break;
            };
            tokens.push(token);
            input.update(cx, |i, cx| i.extract(range, cx));
        }
        for token in tokens.iter().rev() {
            self.add_pill(token);
        }
        self.text = input.read(cx).text().to_string();
        if !tokens.is_empty() {
            self.reveal_pill();
        }
        self.compose(cx);
    }

    /// The query that the pills and the text make.
    fn composed(&self) -> String {
        let mut query = self
            .pills
            .iter()
            .map(|p| p.token.as_str())
            .collect::<Vec<_>>()
            .join(" ");
        if !query.is_empty() && !self.text.is_empty() {
            query.push(' ');
        }
        query.push_str(&self.text);
        query
    }

    /// Rebuilds the query from the pills and the text, and searches.
    fn compose(&mut self, cx: &mut Context<Self>) {
        let query = self.composed();
        if query != self.query {
            self.query = query;
            self.schedule(cx);
        }
        cx.notify();
    }

    /// The selected pill, unless the caret or selection was set since: one
    /// rule for every way of moving it.
    fn selected_pill(&self, cx: &App) -> Option<usize> {
        let (ix, at) = self.pill_selection?;
        (at == self.input.read(cx).selection_generation()).then_some(ix)
    }

    fn pill_text(&self, ix: usize, cx: &App) -> Rc<PillText> {
        let pill = &self.pills[ix];
        let l = i18n::gpui::localizer(cx);
        let mut built = pill.text.borrow_mut();
        if let Some(text) = built.as_ref().filter(|t| Arc::ptr_eq(&t.locale, &l)) {
            return text.clone();
        }
        let (filter, value) = (pill.prefix.as_str(), pill.value());
        let text = Rc::new(PillText {
            label: [filter, value].join(" ").into(),
            name: t!(l, "search-pill", filter = filter, value = value)
                .into_owned()
                .into(),
            remove: t!(l, "search-pill-remove", filter = filter, value = value)
                .into_owned()
                .into(),
            locale: l,
        });
        *built = Some(text.clone());
        text
    }

    /// Scrolls the pills to the selected one, or to the caret after the last.
    fn reveal_pill(&self) {
        let selected = self.pill_selection.map(|(ix, _)| ix);
        self.pill_scroll
            .scroll_to_item(selected.unwrap_or(self.pills.len()));
    }

    fn remove_pill(&mut self, ix: usize, cx: &mut Context<Self>) {
        if ix < self.pills.len() {
            self.pills.remove(ix);
            self.pill_selection = None;
            self.compose(cx);
        }
    }

    fn select_pill(&mut self, pill: Option<usize>, cx: &mut Context<Self>) {
        let at = self.input.read(cx).selection_generation();
        self.pill_selection = pill.map(|ix| (ix, at));
        self.reveal_pill();
        cx.stop_propagation();
        cx.notify();
    }

    /// The caret is at the start of the text and there is a pill before it.
    fn at_pills(&self, cx: &App) -> bool {
        !self.pills.is_empty()
            && !self.input.read(cx).is_composing()
            && self.input.read(cx).caret() == Some(0)
    }

    fn pill_left(&mut self, _: &Left, _: &mut Window, cx: &mut Context<Self>) {
        match self.selected_pill(cx) {
            Some(i) => self.select_pill(Some(i.saturating_sub(1)), cx),
            None if self.at_pills(cx) => self.select_pill(Some(self.pills.len() - 1), cx),
            None => {}
        }
    }

    fn pill_right(&mut self, _: &Right, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(i) = self.selected_pill(cx) {
            self.select_pill(Some(i + 1).filter(|&n| n < self.pills.len()), cx);
        }
    }

    fn pill_backspace(&mut self, _: &Backspace, _: &mut Window, cx: &mut Context<Self>) {
        match self.selected_pill(cx) {
            Some(i) => {
                self.remove_pill(i, cx);
                cx.stop_propagation();
            }
            None if self.at_pills(cx) => self.select_pill(Some(self.pills.len() - 1), cx),
            None => {}
        }
    }

    fn pill_delete(&mut self, _: &Delete, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(i) = self.selected_pill(cx) {
            self.remove_pill(i, cx);
            self.select_pill(Some(i).filter(|&n| n < self.pills.len()), cx);
        }
    }

    /// Copying all the text copies the whole query, pills included.
    fn copy_query(&mut self, _: &CopyText, _: &mut Window, cx: &mut Context<Self>) {
        let input = self.input.read(cx);
        if !self.pills.is_empty() && input.selection().range() == (0..input.text().len()) {
            crate::text_input::copy_in_place_of_selection(self.query.clone(), cx);
            cx.stop_propagation();
        }
    }

    fn note_paste(&mut self, _: &Paste, _: &mut Window, cx: &mut Context<Self>) {
        let pasted = cx
            .read_from_clipboard()
            .and_then(|c| c.text())
            .unwrap_or_default();
        self.pasted = !pasted.is_empty();
        self.input.update(cx, |i, _| {
            i.space_after_paste = joins_next_word(i.text(), i.selection().range(), &pasted);
        });
    }

    fn schedule(&mut self, cx: &mut Context<Self>) {
        if self.query.trim().is_empty() {
            // Nothing to wait for: clear at once.
            self.pending = None;
            self.fire(cx);
            return;
        }
        self.pending = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(DEBOUNCE).await;
            this.update(cx, |this, cx| {
                this.pending = None;
                this.fire(cx);
            })
            .ok();
        }));
    }

    fn fire(&mut self, cx: &mut Context<Self>) {
        // A new search: a page asked for earlier is not coming.
        self.more_requested = false;
        self.more_loading = false;
        let q = self.query.trim().to_string();
        let scope = self.scope;
        let sort = self.effective_sort();
        self.session
            .update(cx, |s, cx| s.search(scope, q, sort, cx));
    }

    /// When a page the user asked for fails, scrolls to the end so the note
    /// and "Show more results" are seen: the button was gone while the page
    /// loaded, which clamped the offset. Only on that transition.
    fn reveal_more_error(&mut self, cx: &App) {
        let err = self.session.read(cx).search_results().more_error;
        if err && !self.more_error_seen && self.more_requested {
            self.scroll.scroll_to_bottom();
        }
        if err {
            self.more_requested = false;
        }
        self.more_error_seen = err;
    }

    /// Whether the page "Show more results" asked for is loading: the
    /// button then stays, inert, so the keyboard focus is not lost.
    fn loading_more(&self, cx: &App) -> bool {
        let r = self.session.read(cx).search_results();
        self.more_requested && r.pending && !r.more
    }

    /// Ends a "Show more results" request once its page has answered.
    fn settle_more(&mut self, cx: &App) {
        if !self.more_requested {
            return;
        }
        let pending = self.session.read(cx).search_results().pending;
        if pending {
            self.more_loading = true;
        } else if self.more_loading {
            self.more_requested = false;
            self.more_loading = false;
        }
    }

    fn sync_selection(&mut self, cx: &mut Context<Self>) {
        let r = self.session.read(cx).search_results();
        if r.query != self.seen {
            self.seen = r.query.clone();
            self.selected = 0;
            self.picked = None;
        }
        let n = if self.showing_recent() {
            self.recent.len()
        } else {
            r.rows.len() + r.remote.len()
        };
        self.selected = self.selected.min(n.saturating_sub(1));
        self.follow_picked(cx);
    }

    /// Moves the selection to where the picked hit now is.
    fn follow_picked(&mut self, cx: &mut Context<Self>) {
        let Some(picked) = &self.picked else {
            return;
        };
        let r = self.session.read(cx).search_results();
        let is_picked = |ix: usize| {
            let at = self.order.get(ix).copied().unwrap_or(ix);
            row_at(r, at).is_some_and(|row| row.target == *picked)
        };
        // Hits of one message share a target: stay on the one selected.
        if is_picked(self.selected) {
            return;
        }
        if let Some(ix) = (0..r.rows.len() + r.remote.len()).find(|&ix| is_picked(ix)) {
            self.selected = ix;
            self.reveal_selected(cx);
        }
    }

    /// Remembers the selected hit as the one the user moved to.
    fn pick_hit(&mut self, cx: &App) {
        self.picked = self.hit_at(self.selected, cx).map(|row| row.target);
    }

    /// Scrolls the list to the selected hit. Children of the list are the
    /// notes, the count line, then the hits (with a header before the server's).
    fn reveal_selected(&self, cx: &App) {
        let r = self.session.read(cx).search_results();
        let header = usize::from(
            self.effective_sort() == SearchSort::Relevant
                && self.selected >= r.rows.len()
                && !r.remote.is_empty(),
        );
        // The "more results" failure note sits after the hits: not in the lead.
        let lead = self.notes(cx).len() + 1;
        self.scroll.scroll_to_item(lead + self.selected + header);
    }

    /// The lines of the context pane: the selected message hit with the
    /// messages around it, or the hit alone while those are not known.
    pub fn preview(&self) -> &[PreviewLine] {
        &self.preview
    }

    /// Reads the context of the selected hit again; asks the source once
    /// per hit when it has none.
    fn refresh_preview(&mut self, cx: &mut Context<Self>) {
        let row = self.hit_at(self.selected, cx);
        let message = row.as_ref().and_then(|r| match &r.target {
            SearchTarget::Message(id) => Some(id.clone()),
            _ => None,
        });
        // Only a change of the selected hit is reported, never a redraw.
        if self.asked.as_ref() != Some(&message) && (message.is_some() || self.asked.is_some()) {
            self.asked = Some(message.clone());
            let ask = message.clone();
            self.session.update(cx, |s, cx| s.load_context(ask, cx));
        }
        let (Some(row), Some(id)) = (row, message) else {
            self.preview_for = None;
            self.preview_link = None;
            self.preview.clear();
            return;
        };
        if self.preview_for.as_ref() != Some(&id) {
            // A closed pane comes back for another hit.
            self.context_closed = false;
        }
        self.preview_link = self.session.read(cx).message_link(&id);
        let mut lines = self.session.read(cx).context(&id, cx);
        if lines.is_empty() {
            lines = vec![PreviewLine {
                id: id.clone(),
                author: row.author.clone(),
                avatar: None,
                time: row.time.clone(),
                text: row.snippet.clone(),
                mention: false,
            }];
        }
        self.preview_where = format!("{} \u{b7} {}", row.conversation, row.time).into();
        self.preview_for = Some(id);
        self.preview = lines;
    }

    /// Sets the context pane's width (the host knows the window's room);
    /// `None` hides it.
    pub fn set_context_width(&mut self, width: Option<gpui::Pixels>) {
        self.context_width = width;
    }

    /// Whether the context pane is drawn: there is room, a query, and the
    /// user has not closed it for this hit.
    pub fn context_shown(&self) -> bool {
        self.context_width.is_some() && !self.query.trim().is_empty() && !self.context_closed
    }

    /// The context pane's close button: hides it until another hit is chosen.
    pub fn close_context(&mut self, cx: &mut Context<Self>) {
        self.context_closed = true;
        cx.notify();
    }

    /// "Copy link": puts the provider's link to the hit in context on the
    /// clipboard and marks the button; false when it has none.
    pub fn copy_link(&mut self, cx: &mut Context<Self>) -> bool {
        match self.preview_link.clone() {
            Some(url) => {
                let key = copy_link_key(&url);
                crate::copy_feedback::copy(key, gpui::ClipboardItem::new_string(url), cx);
                true
            }
            None => false,
        }
    }

    /// Draws the panel as a full screen rather than a side panel.
    pub fn set_full(&mut self) {
        self.full = true;
    }

    /// The host has panes: ⌥-click (a middle click on Linux and Windows) on a
    /// conversation or message hit asks for a new one.
    pub fn set_split_clicks(&mut self) {
        self.split_clicks = true;
    }

    /// A filter button: opens its select, or closes it when it is open.
    pub fn toggle_filter_menu(
        &mut self,
        prefix: &'static str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.menu.take().is_some_and(|m| m.prefix == prefix) {
            cx.notify();
            return;
        }
        self.sort_open = false;
        self.menu_input.update(cx, |i, cx| i.set_text("", cx));
        let l = i18n::gpui::localizer(cx);
        let mut choices = match prefix {
            "has:" => has_choices(&l),
            "before:" | "after:" => Vec::new(),
            _ => self.session.read(cx).filter_choices(prefix),
        };
        if !single_valued(prefix) {
            // A value typed by hand is offered too, so it can be unticked.
            for v in filter_values(&self.query, prefix) {
                if !choices.iter().any(|c| c.value == v) {
                    choices.push(FilterChoice::new(v.to_string(), v.to_string()));
                }
            }
        }
        let today = crate::now(cx)
            .to_zoned_datetime(crate::time_zone(cx))
            .date();
        let current = filter_values(&self.query, prefix).first().copied();
        let month = crate::datetime_picker::view_month(current.unwrap_or_default(), today);
        self.menu = Some(FilterMenu {
            prefix,
            today,
            month,
            choices,
        });
        self.refresh_date_choices(cx);
        self.focus_menu_field(window, cx);
        cx.notify();
    }

    /// The date selects follow what is typed in their field.
    fn refresh_date_choices(&mut self, cx: &mut Context<Self>) {
        let Some(prefix) = self.menu.as_ref().map(|m| m.prefix) else {
            return;
        };
        if !single_valued(prefix) {
            return;
        }
        let typed = self.menu_input.read(cx).text().to_string();
        let l = i18n::gpui::localizer(cx);
        if let Some(menu) = self.menu.as_mut() {
            menu.choices = date_choices(prefix, menu.today, &typed, &l);
            if let Some(day) = crate::datetime_picker::parse_date(&typed) {
                menu.month = (day.year(), day.month());
            }
        }
    }

    fn focus_menu_field(&self, window: &mut Window, cx: &mut Context<Self>) {
        let field = self.menu_input.read(cx).focus_handle(cx);
        window.defer(cx, move |window, cx| window.focus(&field, cx));
    }

    /// Ticks or unticks `value` of the open select, which stays open.
    fn pick(&mut self, value: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(prefix) = self.menu.as_ref().map(|m| m.prefix) else {
            return;
        };
        let q = toggle_value(&self.query, prefix, value);
        self.set_query(q, cx);
        self.focus_menu_field(window, cx);
    }

    /// A day of the calendar: sets the filter and closes the select.
    fn pick_day(&mut self, day: Date, window: &mut Window, cx: &mut Context<Self>) {
        let Some(prefix) = self.menu.take().map(|m| m.prefix) else {
            return;
        };
        let day = day.to_string();
        if !filter_values(&self.query, prefix).contains(&day.as_str()) {
            let q = toggle_value(&self.query, prefix, &day);
            self.set_query(q, cx);
        }
        let field = self.input.read(cx).focus_handle(cx);
        window.focus(&field, cx);
        cx.notify();
    }

    fn shift_calendar(&mut self, delta: i8, cx: &mut Context<Self>) {
        if let Some(menu) = self.menu.as_mut() {
            let (y, m) = menu.month;
            menu.month = crate::datetime_picker::shift_month(y, m, delta);
            cx.notify();
        }
    }

    /// The month under the date presets, with its arrows.
    fn render_calendar(&self, cx: &mut Context<Self>) -> Option<gpui::AnyElement> {
        use themes::metrics as m;
        let menu = self.menu.as_ref().filter(|x| single_valued(x.prefix))?;
        let (today, (year, month)) = (menu.today, menu.month);
        let selected = filter_values(&self.query, menu.prefix)
            .first()
            .and_then(|v| crate::datetime_picker::parse_date(v));
        let theme = cx.theme().clone();
        let colors = theme.colors();
        let tokens = parla_tokens(&theme);
        let l = i18n::gpui::localizer(cx);
        let heading = t!(
            l,
            "send-later-month",
            month = crate::datetime_picker::month_name(month, &l),
            year = year.to_string()
        )
        .into_owned();
        let nav = |id: &'static str, icon, label: String, delta: i8| {
            let this = cx.entity();
            crate::controls::icon_button_sized(
                id,
                icon,
                label,
                crate::controls::IconButtonSize::Small,
                colors,
                move |_, cx| this.update(cx, |p, cx| p.shift_calendar(delta, cx)),
            )
            .debug_selector(move || id.to_string())
        };
        let prev = nav(
            "search-date-prev",
            IconName::ChevLeft,
            t!(l, "send-later-prev-month").into_owned(),
            -1,
        );
        let next = nav(
            "search-date-next",
            IconName::ChevRight,
            t!(l, "send-later-next-month").into_owned(),
            1,
        );
        let head = crate::datetime_picker::weekday_head("search-date", &tokens, &l);
        let days = crate::datetime_picker::calendar_days(
            "search-date",
            (year, month),
            selected,
            today,
            None,
            colors,
            &tokens,
            cx,
            |this: &mut Self, day, window, cx| this.pick_day(day, window, cx),
        );
        Some(
            div()
                .flex()
                .flex_col()
                .flex_none()
                .w(m::LAYOUT_DAY_TILE * 8.0)
                .border_t(themes::metrics::border_width_hairline())
                .border_color(tokens.border_subtle)
                .pt(SPACE_2)
                .mt(SPACE_2)
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .px(SPACE_4)
                        .child(prev)
                        .child(
                            div()
                                .text_size(font_size_sm())
                                .font_weight(font_weight_semibold())
                                .child(heading),
                        )
                        .child(next),
                )
                .child(head)
                .child(days)
                .into_any_element(),
        )
    }

    /// The choices of the open select matching its field: a date typed there
    /// is always kept.
    fn menu_matches(&self, cx: &App) -> Vec<FilterChoice> {
        let Some(menu) = &self.menu else {
            return Vec::new();
        };
        let labels: Vec<SharedString> = menu.choices.iter().map(|c| c.label.clone()).collect();
        crate::settings_controls::select_matches(&labels, self.menu_input.read(cx).text())
            .into_iter()
            .take(MAX_CHOICE_ROWS)
            .map(|i| menu.choices[i].clone())
            .collect()
    }

    /// The button of filter `ix` and, while open, its select.
    fn render_filter(&self, ix: usize, window: &mut Window, cx: &mut Context<Self>) -> gpui::Div {
        use themes::metrics as m;
        let (prefix, icon) = FILTERS[ix];
        let theme = cx.theme().clone();
        let colors = *theme.colors();
        let tokens = parla_tokens(&theme);
        let l = i18n::gpui::localizer(cx);
        let values = filter_values(&self.query, prefix);
        let on = !values.is_empty();
        let label: SharedString = match values.split_first() {
            Some((first, rest)) => {
                let first = first.trim_start_matches(['#', '@']);
                if rest.is_empty() {
                    format!("{prefix} {first}").into()
                } else {
                    format!("{prefix} {first} +{}", rest.len()).into()
                }
            }
            None => SharedString::new_static(prefix),
        };
        let (fg, bg, border) = if on {
            (
                tokens.accent_soft_text,
                colors.accent_soft,
                gpui::transparent_black(),
            )
        } else {
            (
                colors.text_muted,
                colors.surface_background,
                colors.border_strong,
            )
        };
        let hover = colors.element_hover;
        let open = self.menu.as_ref().is_some_and(|m| m.prefix == prefix);
        let trigger = div()
            .id(("search-filter", ix))
            .debug_selector(move || format!("search-filter-{ix}"))
            .role(gpui::Role::Button)
            // The chosen values are part of the name, so they are announced.
            .aria_label(if on {
                [filter_label(prefix, &l), values.join(", ")].join(" ")
            } else {
                filter_label(prefix, &l)
            })
            .aria_expanded(open)
            .flex()
            .items_center()
            .gap(SPACE_3)
            .h(m::ruled_rows(
                m::LAYOUT_FILTER_BUTTON,
                &[m::font_size_sm()],
                m::border_width_hairline() * 2.0,
            ))
            .px(SPACE_5)
            .rounded(radius_md())
            .border(themes::metrics::border_width_hairline())
            .border_color(border)
            .bg(bg)
            .text_color(fg)
            .text_size(font_size_sm())
            .font_weight(font_weight_medium())
            .cursor_pointer()
            .tab_stop(true)
            .focusable()
            .focus_visible(crate::controls::focus_style(&colors))
            .when(!on, move |d| d.hover(move |d| d.bg(hover)))
            .child(Icon::new(icon).size(m::ICON_SIZE_SM).color(fg))
            .child(label)
            .child(
                Icon::new(IconName::ChevDown)
                    .size(m::ICON_SIZE_SM)
                    .color(fg),
            );
        let trigger = crate::controls::on_activate(trigger, cx, move |this, window, cx| {
            this.toggle_filter_menu(prefix, window, cx)
        });
        let matches = if open {
            self.menu_matches(cx)
        } else {
            Vec::new()
        };
        let rows = open.then(|| {
            let a11y = window.is_a11y_active();
            matches
                .iter()
                .enumerate()
                .map(|(n, c)| {
                    use crate::a11y::Named as _;
                    let chosen = values.contains(&&*c.value);
                    let value = c.value.clone();
                    let el = crate::settings_controls::select_option(
                        format!("search-choice-{n}"),
                        c.label.clone(),
                        chosen,
                        &colors,
                    )
                    .debug_selector(move || format!("search-choice-{n}"))
                    .a11y_option(a11y, || c.label.clone(), chosen);
                    crate::controls::on_activate(el, cx, move |this, window, cx| {
                        this.pick(&value, window, cx)
                    })
                })
                .collect()
        });
        let calendar = open
            .then(|| self.render_calendar(cx))
            .flatten()
            .map(|c| (self.calendar_focus.clone(), c));
        let this = cx.entity();
        let first = matches.first().map(|c| {
            let (this, value) = (this.clone(), c.value.clone());
            Rc::new(move |window: &mut Window, cx: &mut App| {
                this.update(cx, |p, cx| p.pick(&value, window, cx))
            }) as crate::settings_controls::PickFn
        });
        crate::settings_controls::select_with_field(
            format!("search-filter-{ix}"),
            trigger,
            m::LAYOUT_FILTER_BUTTON,
            rows,
            &self.menu_input,
            calendar,
            first,
            t!(l, "select-no-matches").into_owned().into(),
            &colors,
            move |_, cx| {
                this.update(cx, |p, cx| {
                    p.menu = None;
                    cx.notify();
                })
            },
            window,
            cx,
        )
    }

    /// The field's clear button.
    pub fn clear(&mut self, cx: &mut Context<Self>) {
        self.set_query(String::new(), cx);
    }

    /// "Jump to message": opens the selected hit's conversation at it.
    pub fn jump(&mut self, cx: &mut Context<Self>) {
        if let Some(id) = self.preview_for.clone() {
            self.remember(cx);
            cx.emit(SearchPanelEvent::Open(id));
        }
    }

    fn open_selected(&mut self, cx: &mut Context<Self>) {
        if let Some(row) = self.hit_at(self.selected, cx) {
            self.remember(cx);
            cx.emit(open_event(&row.target));
        }
    }

    /// Keys the field leaves to the panel: choosing and moving through the hits, closing.
    fn on_key_down(&mut self, ev: &KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        let k = &ev.keystroke;
        let m = &k.modifiers;
        if m.platform || m.control || m.alt || m.shift || self.input.read(cx).is_composing() {
            return;
        }
        let recent = self.showing_recent();
        let rows = if recent {
            self.recent.len()
        } else {
            self.hit_count(cx)
        };
        match k.key.as_str() {
            "escape" => cx.emit(SearchPanelEvent::Close),
            "enter" if recent => self.run_recent(self.selected, cx),
            "enter" => self.open_selected(cx),
            "down" => {
                self.selected = (self.selected + 1).min(rows.saturating_sub(1));
                if !recent {
                    self.pick_hit(cx);
                }
                self.reveal_selected(cx);
                self.refresh_preview(cx);
            }
            "up" => {
                self.selected = self.selected.saturating_sub(1);
                if !recent {
                    self.pick_hit(cx);
                }
                self.reveal_selected(cx);
                self.refresh_preview(cx);
            }
            _ => return,
        }
        cx.stop_propagation();
        cx.notify();
    }
}

impl<S: SearchSource + 'static> Focusable for SearchPanel<S> {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.input.read(cx).focus_handle(cx)
    }
}

impl<S: SearchSource + 'static> Render for SearchPanel<S> {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        use themes::metrics as m;
        let focused = self.input.read(cx).focus_handle(cx).is_focused(window);
        let name = t!(cx, "search-placeholder").into_owned();
        let placeholder = if self.pills.is_empty() {
            name.clone()
        } else {
            String::new()
        };
        self.input.update(cx, |i, _| {
            i.set_aria_label(name);
            i.set_placeholder(placeholder);
        });
        let theme = cx.theme().clone();
        let colors = theme.colors();
        let tokens = parla_tokens(&theme);
        let results = self.session.read(cx).search_results();
        let blank = self.query.trim().is_empty();
        let provider = self.session.read(cx).provider_name().to_string();
        let remote_search = self.session.read(cx).remote_search();
        let notes = self.notes(cx);
        let highlight = HighlightStyle {
            font_weight: Some(font_weight_bold()),
            background_color: Some(tokens.message_mention_background),
            underline: Some(gpui::UnderlineStyle {
                thickness: SPACE_1,
                color: Some(tokens.logo.accent_1),
                wavy: false,
            }),
            ..Default::default()
        };
        let mut body = div()
            .id("search-results")
            .debug_selector(|| "search-results".into())
            .gap(SPACE_4)
            .pt(SPACE_4)
            .pb(SPACE_4)
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .track_scroll(&self.scroll)
            .overflow_y_scroll();
        for n in notes {
            body = body.child(note(&n, colors.text_muted));
        }
        let total = results.rows.len() + results.remote.len();
        if blank && !self.recent.is_empty() {
            let clear_label: SharedString = t!(cx, "search-recent-clear").into_owned().into();
            let clear_button = crate::controls::on_activate(
                div()
                    .id("search-recent-clear")
                    .debug_selector(|| "search-recent-clear".into())
                    .role(gpui::Role::Button)
                    .aria_label(clear_label.clone())
                    .tab_stop(true)
                    .focusable()
                    .focus_visible(crate::controls::focus_style(colors))
                    .rounded(m::radius_sm())
                    .px(SPACE_3)
                    .text_color(colors.text_accent)
                    .font_weight(font_weight_medium())
                    .cursor_pointer()
                    .child(clear_label),
                cx,
                |this, window, cx| {
                    this.clear_recent(cx);
                    let f = this.input.read(cx).focus_handle(cx);
                    window.focus(&f, cx);
                },
            );
            body = body.child(
                div()
                    .debug_selector(|| "search-recent-header".into())
                    .flex()
                    .items_center()
                    .justify_between()
                    .px(SPACE_6)
                    .py(SPACE_2)
                    .text_size(font_size_xs())
                    .text_color(tokens.text_subtle)
                    .child(t!(cx, "search-recent").into_owned())
                    .child(clear_button),
            );
            for (ix, row) in self.recent.iter().enumerate() {
                let selected = ix == self.selected;
                let el = div()
                    .id(("search-recent", ix))
                    .debug_selector(move || format!("search-recent-{ix}"))
                    .role(gpui::Role::Button)
                    .aria_label(row.aria.clone())
                    .mx(SPACE_6)
                    .px(SPACE_6)
                    .py(SPACE_4)
                    .flex()
                    .items_center()
                    .gap(SPACE_4)
                    .rounded(m::radius_control_lg())
                    .border(themes::metrics::border_width_hairline())
                    .border_color(if selected {
                        colors.text_accent
                    } else {
                        colors.border
                    })
                    .bg(colors.surface_background)
                    .when(selected, |d| {
                        d.shadow(vec![crate::controls::ring_band(
                            colors.accent_soft,
                            m::LAYOUT_SELECTION_RING,
                            false,
                        )])
                    })
                    .text_size(font_size_md())
                    .cursor_pointer()
                    .tab_stop(true)
                    .focusable()
                    .focus_visible(crate::controls::focus_style(colors))
                    .child(
                        Icon::new(IconName::Clock)
                            .size(m::ICON_SIZE_SM)
                            .color(tokens.text_subtle),
                    )
                    .child(div().flex_1().min_w_0().truncate().child(row.label.clone()));
                body = body.child(crate::controls::on_activate(
                    crate::controls::no_focus_on_click(el),
                    cx,
                    move |this, window, cx| {
                        this.run_recent(ix, cx);
                        let f = this.input.read(cx).focus_handle(cx);
                        window.focus(&f, cx);
                    },
                ));
            }
        } else if blank {
            body = body.child(note(&t!(cx, "search-hint"), colors.text_muted));
        } else if total == 0 {
            body = body.child(note(&t!(cx, "search-no-results"), colors.text_muted));
        } else {
            body = body.child(
                note(
                    &results_count_label(results, cx.localizer()),
                    tokens.text_subtle,
                )
                .debug_selector(|| "search-count".into()),
            );
        }
        if !blank {
            let local_len = results.rows.len();
            // By time the device's and the server's hits interleave: no header.
            let by_source = self.effective_sort() == SearchSort::Relevant;
            // Before the order catches up with new results, they show as they came.
            let fresh = self.order.len() == total;
            for ix in 0..total {
                let at = if fresh { self.order[ix] } else { ix };
                let Some(row) = row_at(results, at) else {
                    continue;
                };
                if by_source && ix == local_len && !results.remote.is_empty() {
                    body = body.child(note(
                        &t!(cx, "search-from-provider", provider = provider.as_str()),
                        colors.text_muted,
                    ));
                }
                let spans = highlight_spans(&row.snippet, &results.query);
                let target = row.target.clone();
                let selected = ix == self.selected;
                let message = matches!(row.target, SearchTarget::Message(_));
                // Where the hit is: a channel ("#name") gets the hash icon
                // and its bare name, a direct message the person icon.
                let (where_icon, where_name) = match row.conversation.strip_prefix('#') {
                    Some(name) => (IconName::Hash, SharedString::from(name.to_string())),
                    None => (IconName::User, row.conversation.clone()),
                };
                let el = div()
                    .id(("search-hit", ix))
                    .debug_selector(move || format!("search-hit-{ix}"))
                    .mx(SPACE_6)
                    .px(SPACE_6)
                    .py(SPACE_5)
                    .flex()
                    .gap(SPACE_5)
                    .rounded(m::radius_control_lg())
                    .border(themes::metrics::border_width_hairline())
                    .border_color(if selected {
                        colors.text_accent
                    } else {
                        colors.border
                    })
                    .bg(colors.surface_background)
                    .when(selected, |d| {
                        // The selected hit's soft accent ring.
                        d.shadow(vec![crate::controls::ring_band(
                            colors.accent_soft,
                            m::LAYOUT_SELECTION_RING,
                            false,
                        )])
                    })
                    .text_size(font_size_md())
                    .cursor_pointer()
                    .map(|d| {
                        // A person is a profile, not something a pane holds.
                        let split = self.split_clicks && !matches!(target, SearchTarget::Person(_));
                        let click =
                            Rc::new(cx.listener(move |this, ev: &gpui::ClickEvent, _, cx| {
                                let apart = split && crate::controls::is_split_click(ev);
                                if !apart && !ev.standard_click() {
                                    return;
                                }
                                this.selected = ix;
                                this.pick_hit(cx);
                                this.remember(cx);
                                cx.emit(if apart {
                                    SearchPanelEvent::OpenInSplit(target.clone())
                                } else {
                                    open_event(&target)
                                });
                            }));
                        let aux = click.clone();
                        d.on_click(move |ev, w, cx| click(ev, w, cx))
                            .when(split, |d| d.on_aux_click(move |ev, w, cx| aux(ev, w, cx)))
                    })
                    .when(message, |d| {
                        d.child(
                            div()
                                .flex_none()
                                .debug_selector(move || format!("search-hit-avatar-{ix}"))
                                .child(crate::message_row::avatar_sized(
                                    &row.author,
                                    &theme,
                                    m::LAYOUT_MSG_AVATAR,
                                    None,
                                )),
                        )
                    })
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .flex_1()
                            .min_w_0()
                            .gap(SPACE_2)
                            .when(!row.conversation.is_empty(), |d| {
                                d.child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap(SPACE_2)
                                        .text_size(font_size_xs())
                                        .text_color(tokens.text_subtle)
                                        .child(
                                            Icon::new(where_icon)
                                                .size(m::ICON_SIZE_SM)
                                                .color(tokens.text_subtle),
                                        )
                                        .child(where_name)
                                        .child("\u{b7}")
                                        .child(row.time.clone()),
                                )
                            })
                            .when(!row.author.is_empty(), |d| {
                                d.child(
                                    div()
                                        .font_weight(font_weight_semibold())
                                        .child(row.author.clone()),
                                )
                            })
                            .child(
                                StyledText::new(row.snippet.clone())
                                    .with_highlights(spans.into_iter().map(|r| (r, highlight))),
                            ),
                    );
                body = body.child(el);
            }
            if let Some(text) = self.more_note(cx) {
                body = body.child(
                    note(&text, colors.text_muted)
                        .id("search-more-error")
                        .debug_selector(|| "search-more-error".into())
                        .role(gpui::Role::Status)
                        .aria_label(text.clone()),
                );
            }
            let loading = self.loading_more(cx);
            if results.more || loading {
                // While its page loads the button stays, inert and saying
                // so, so the keyboard focus on it is kept.
                let more_label = if loading {
                    t!(cx, "search-more-loading").into_owned()
                } else {
                    t!(cx, "search-more").into_owned()
                };
                body = body.child(crate::controls::on_activate(
                    div()
                        .id("search-more")
                        .debug_selector(|| "search-more".into())
                        .role(gpui::Role::Button)
                        .aria_label(more_label.clone())
                        .track_focus(&self.more_focus)
                        .focus_visible(crate::controls::focus_style(colors))
                        // The ring fits the label, not the panel's width.
                        .self_start()
                        .rounded(m::radius_sm())
                        .px(SPACE_6)
                        .py(SPACE_4)
                        .text_size(font_size_xs())
                        .font_weight(font_weight_medium())
                        .when(!loading, |d| d.cursor_pointer())
                        .text_color(if loading {
                            colors.text_muted
                        } else {
                            colors.text_accent
                        })
                        .child(more_label),
                    cx,
                    |this, _, cx| this.show_more(cx),
                ));
            } else if self.more_focus.is_focused(window) {
                // The last page arrived and took the button away: the field
                // takes the focus, so Down walks on into the new hits.
                let field = self.input.read(cx).focus_handle(cx);
                window.defer(cx, move |w, cx| w.focus(&field, cx));
            }
        }
        let mut tabs = div()
            .flex()
            .gap(SPACE_7)
            .px(SPACE_6)
            .border_b(themes::metrics::border_width_hairline())
            .border_color(tokens.border_subtle)
            .text_size(font_size_sm());
        if remote_search {
            for sc in SearchScope::ALL {
                let active = sc == self.scope;
                // The tab's count: the hits of the scope searched (one
                // scope is searched at a time).
                let count = (active && !blank && total > 0).then(|| {
                    div()
                        .debug_selector(|| "search-scope-count".into())
                        .px(SPACE_3)
                        .rounded(m::radius_full())
                        .bg(tokens.signal_soft)
                        .text_color(tokens.signal_text)
                        .text_size(font_size_2xs())
                        .font_weight(font_weight_semibold())
                        .child(total.to_string())
                });
                tabs = tabs.child(
                    div()
                        .id(("search-scope", sc as usize))
                        .debug_selector(move || format!("search-scope-{}", sc as usize))
                        .cursor_pointer()
                        .h(SPACE_10)
                        .flex()
                        .items_center()
                        .gap(SPACE_3)
                        .border_b(themes::metrics::border_width_strong())
                        .border_color(if active {
                            tokens.signal
                        } else {
                            gpui::transparent_black()
                        })
                        .text_color(if active {
                            colors.text
                        } else {
                            colors.text_muted
                        })
                        .font_weight(if active {
                            font_weight_semibold()
                        } else {
                            font_weight_medium()
                        })
                        .child(sc.label(cx.localizer()))
                        .children(count)
                        .on_click(cx.listener(move |this, _, _, cx| this.set_scope(sc, cx))),
                );
            }
        }
        // The field (board Search): search icon, the input, and a clear
        // button while it holds text; the 2px focus ring while focused.
        let clear = (!self.query.is_empty()).then(|| {
            let this = cx.entity();
            // A click leaves the caret in the field.
            crate::controls::no_focus_on_click(crate::controls::icon_button(
                "search-clear",
                IconName::X,
                t!(cx, "search-clear").into_owned(),
                colors,
                move |window, cx| {
                    this.update(cx, |p, cx| {
                        p.clear(cx);
                        let f = p.input.read(cx).focus_handle(cx);
                        window.focus(&f, cx);
                    })
                },
            ))
            .debug_selector(|| "search-clear".into())
        });
        let pills: Vec<_> = (0..self.pills.len())
            .map(|ix| self.render_pill(ix, cx))
            .collect();
        let words = div()
            .id("search-pills")
            .flex()
            .flex_1()
            .flex_wrap()
            .items_center()
            .gap(SPACE_2)
            .min_w_0()
            .max_h(m::LAYOUT_SEARCH_FIELD * 3.0)
            .py(SPACE_2)
            .track_scroll(&self.pill_scroll)
            .overflow_y_scroll()
            .children(pills)
            .child(
                div()
                    .flex_1()
                    .min_w(m::LAYOUT_SEARCH_FIELD * 3.0)
                    .child(self.input.clone()),
            );
        let field = div()
            .id("search-field")
            .debug_selector(|| "search-field".into())
            .capture_action(cx.listener(Self::pill_left))
            .capture_action(cx.listener(Self::pill_right))
            .capture_action(cx.listener(Self::pill_backspace))
            .capture_action(cx.listener(Self::pill_delete))
            .capture_action(cx.listener(Self::copy_query))
            .capture_action(cx.listener(Self::note_paste))
            .capture_any_mouse_down(cx.listener(|this, _, _, cx| {
                if this.pill_selection.take().is_some() {
                    cx.notify();
                }
            }))
            .flex()
            .flex_none()
            .items_center()
            .gap(SPACE_4)
            .min_h(m::LAYOUT_SEARCH_FIELD)
            .mx(SPACE_6)
            .mt(SPACE_4)
            .pl(SPACE_5)
            .pr(SPACE_3)
            .rounded(m::radius_control_lg())
            .border(themes::metrics::border_width_hairline())
            .border_color(tokens.border_control)
            .bg(colors.surface_background)
            .text_size(font_size_lg())
            .when(focused, |d| {
                d.border_color(gpui::transparent_black())
                    .shadow(crate::controls::ring(colors))
            })
            .child(
                Icon::new(IconName::Search)
                    .size(m::ICON_SIZE_LG)
                    .color(colors.text_muted),
            )
            .child(words)
            .children(clear);
        // The filter row: one select per filter; a filter the query holds
        // shows its values on the accent ground.
        let mut filters = div()
            .flex()
            .flex_none()
            .flex_wrap()
            .items_center()
            .gap(SPACE_4)
            .mx(SPACE_6)
            .mt(SPACE_5)
            .mb(SPACE_2);
        let (placeholder, aria) = (
            t!(cx, "select-search-placeholder").into_owned(),
            t!(cx, "select-search-label").into_owned(),
        );
        self.menu_input.update(cx, |i, _| {
            i.set_placeholder(placeholder);
            i.set_aria_label(aria);
        });
        for ix in 0..FILTERS.len() {
            filters = filters.child(self.render_filter(ix, window, cx));
        }
        // The sort at the row's end (board Search: "Sort  Most relevant ⌄").
        if self.scope.sortable() {
            filters = filters
                .child(div().flex_1())
                .child(
                    div()
                        .text_size(font_size_xs())
                        .text_color(tokens.text_subtle)
                        .child(t!(cx, "search-sort").into_owned()),
                )
                .child(self.render_sort(window, cx));
        }
        // Kept while a non-message hit is selected, so the width never jumps.
        // It slides in from the right by its width and out again; no room for
        // it takes it away at once.
        let open = self.context_width.filter(|_| self.context_shown());
        if let Some(width) = open {
            self.context_last = width;
        }
        let openness = crate::motion::openness(
            gpui::ElementId::NamedInteger("search-context".into(), cx.entity_id().as_u64()),
            open.is_some(),
            self.context_width.is_none(),
            window,
            cx,
        );
        let width = self.context_last;
        let preview = (open.is_some() || openness > 0.0).then(|| {
            let preview = self.render_preview(width, cx);
            let slot = div()
                .debug_selector(|| "search-context".into())
                .flex_none()
                .w(width * openness)
                .h_full();
            if open.is_none() {
                // Leaving: it takes no more clicks.
                slot.relative()
                    .overflow_hidden()
                    .child(preview.opacity(openness))
                    .child(div().absolute().top_0().left_0().size_full().occlude())
            } else if openness < 1.0 {
                slot.overflow_hidden().child(preview.opacity(openness))
            } else {
                slot.child(preview)
            }
        });
        let list = div()
            .flex()
            .flex_col()
            .map(|d| {
                if self.full {
                    d.flex_1().min_w_0()
                } else {
                    d.flex_none()
                        .flex_shrink_0()
                        .w(themes::metrics::layout_detail_panel())
                }
            })
            .h_full()
            .bg(colors.editor_background)
            .child(
                div()
                    .flex()
                    .justify_between()
                    .items_center()
                    .px(SPACE_6)
                    .h(SPACE_10)
                    .border_b(themes::metrics::border_width_hairline())
                    .border_color(colors.border)
                    .text_size(font_size_lg())
                    .font_weight(font_weight_bold())
                    .child(crate::pane_workspace::titled(
                        div().flex_1().child(t!(cx, "search-title").into_owned()),
                        crate::pane_workspace::name(cx.entity_id(), cx),
                        cx,
                    ))
                    // The panel beside a conversation leaves it to that header.
                    .children(
                        self.full
                            .then(|| crate::header_call_pill(window, cx))
                            .flatten(),
                    )
                    .child(crate::controls::icon_button(
                        "search-close",
                        IconName::X,
                        t!(cx, "close-label").into_owned(),
                        colors,
                        {
                            let this = cx.entity();
                            move |_, cx| this.update(cx, |_, cx| cx.emit(SearchPanelEvent::Close))
                        },
                    )),
            )
            .child(field)
            .child(filters)
            .when(remote_search, |d| d.child(tabs))
            .child(body)
            .when(!remote_search, |d| {
                d.child(note(&t!(cx, "search-local-note"), colors.text_muted))
            });
        div()
            .key_context(KEY_CONTEXT)
            .on_key_down(cx.listener(Self::on_key_down))
            .when(self.full, |d| {
                d.debug_selector(|| "search-screen".into()).size_full()
            })
            .flex()
            .h_full()
            .min_w_0()
            .text_color(colors.text)
            .child(list)
            .children(preview)
    }
}

impl<S: SearchSource + 'static> SearchPanel<S> {
    /// One filter in the field, with its remove button.
    fn render_pill(&self, ix: usize, cx: &mut Context<Self>) -> gpui::Stateful<gpui::Div> {
        use themes::metrics as m;
        let theme = cx.theme().clone();
        let colors = theme.colors();
        let tokens = parla_tokens(&theme);
        let text = self.pill_text(ix, cx);
        let selected = self.selected_pill(cx) == Some(ix);
        let this = cx.entity();
        let remove = crate::controls::icon_button_sized(
            ("search-pill-remove", ix),
            IconName::X,
            text.remove.clone(),
            crate::controls::IconButtonSize::Small,
            colors,
            move |window, cx| {
                this.update(cx, |p, cx| {
                    p.remove_pill(ix, cx);
                    let f = p.input.read(cx).focus_handle(cx);
                    window.focus(&f, cx);
                })
            },
        );
        div()
            .id(("search-pill", ix))
            .debug_selector(move || format!("search-pill-{ix}"))
            .role(gpui::Role::Group)
            .aria_label(text.name.clone())
            .aria_selected(selected)
            .flex()
            .flex_none()
            .items_center()
            .gap(SPACE_1)
            .max_w_full()
            .pl(SPACE_3)
            .rounded(m::radius_md())
            .border(themes::metrics::border_width_hairline())
            .border_color(if selected {
                colors.text_accent
            } else {
                gpui::transparent_black()
            })
            .bg(colors.accent_soft)
            .text_color(tokens.accent_soft_text)
            .text_size(font_size_sm())
            .font_weight(font_weight_medium())
            .child(div().min_w_0().truncate().child(text.label.clone()))
            .child(
                crate::controls::no_focus_on_click(remove)
                    .debug_selector(move || format!("search-pill-remove-{ix}")),
            )
    }

    /// The sort button and, while open, its menu of orders.
    fn render_sort(&self, window: &mut Window, cx: &mut Context<Self>) -> gpui::Div {
        use themes::metrics as m;
        let colors = *cx.theme().colors();
        let l = i18n::gpui::localizer(cx);
        let current = sort_label(self.sort, &l);
        let aria = t!(l, "search-sort-label", sort = current.as_str()).into_owned();
        let trigger = crate::settings_controls::filter_trigger(
            "search-sort",
            current,
            aria,
            self.sort_open,
            &colors,
        );
        let trigger =
            crate::controls::on_activate(trigger, cx, |this, _, cx| this.toggle_sort_menu(cx));
        let options = self.sort_open.then(|| {
            SearchSort::ALL
                .into_iter()
                .map(|sort| {
                    let el = crate::settings_controls::select_option(
                        format!("search-sort-{}", sort_key(sort)),
                        sort_label(sort, &l),
                        sort == self.sort,
                        &colors,
                    );
                    crate::controls::on_activate(el, cx, move |this, _, cx| this.set_sort(sort, cx))
                })
                .collect()
        });
        let this = cx.entity();
        crate::settings_controls::select_below(
            "search-sort",
            trigger,
            m::LAYOUT_FILTER_BUTTON,
            options,
            &colors,
            move |_, cx| {
                this.update(cx, |p, cx| {
                    p.sort_open = false;
                    cx.notify();
                })
            },
            window,
            cx,
        )
    }

    /// The "In context" pane beside the hits (board Search): the selected
    /// hit among its neighbours (dimmed), "Jump to message" and "Copy link".
    fn render_preview(
        &self,
        width: gpui::Pixels,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<gpui::Div> {
        use themes::metrics as m;
        let theme = cx.theme().clone();
        let colors = theme.colors();
        let tokens = parla_tokens(&theme);
        let hit = self.preview_for.clone();
        let mut lines = div()
            .id("search-preview-lines")
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .py(SPACE_4);
        for (n, p) in self.preview.iter().enumerate() {
            let is_hit = hit.as_ref() == Some(&p.id);
            lines = lines.child(
                div()
                    // Each line's avatar needs its own accessibility id: the
                    // lines are often by one person (PAR-147).
                    .id(("search-preview-line", n))
                    .debug_selector(move || format!("search-preview-line-{n}"))
                    .flex()
                    .gap(SPACE_5)
                    .px(SPACE_6)
                    .py(SPACE_3)
                    // The neighbours recede (board `opacity: .65`).
                    .when(!is_hit, |d| {
                        d.opacity(cx.theme().colors().opacity.receded.unwrap_or(0.65))
                    })
                    .when(is_hit, |d| {
                        d.bg(tokens.message_mention_background)
                            .border_l(themes::metrics::border_width_quote())
                            .border_color(tokens.signal)
                    })
                    .child(div().flex_none().child(crate::message_row::avatar_sized(
                        &p.author,
                        &theme,
                        m::LAYOUT_AVATAR_MD,
                        p.avatar.as_ref(),
                    )))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .flex_1()
                            .min_w_0()
                            .gap(SPACE_1)
                            .child(
                                div()
                                    .flex()
                                    .items_baseline()
                                    .gap(SPACE_4)
                                    .child(
                                        div()
                                            .text_size(font_size_md())
                                            .font_weight(font_weight_bold())
                                            .child(p.author.clone()),
                                    )
                                    .child(
                                        div()
                                            .text_size(font_size_xs())
                                            .text_color(tokens.text_subtle)
                                            .child(p.time.clone()),
                                    ),
                            )
                            .child(
                                div()
                                    .text_size(font_size_md())
                                    .text_color(colors.text)
                                    .child(p.text.clone()),
                            ),
                    ),
            );
        }
        let jump = crate::controls::no_focus_on_click(
            crate::controls::button(
                "search-jump",
                t!(cx, "search-jump").into_owned(),
                crate::controls::ButtonKind::Primary,
                true,
                colors,
            )
            .flex_1()
            // Icon first, as on the board: the label is added first.
            .flex_row_reverse()
            .gap(SPACE_3)
            .debug_selector(|| "search-jump".into()),
        )
        .child(
            Icon::new(IconName::ArrowRight)
                .size(m::ICON_SIZE_MD)
                .color(colors.text_on_accent),
        );
        let jump = crate::controls::on_activate(jump, cx, |this, _, cx| this.jump(cx));
        let copy = self.preview_link.as_deref().map(|url| {
            let key = copy_link_key(url);
            let label =
                crate::copy_feedback::label(&key, t!(cx, "search-copy-link").into_owned(), cx);
            let button = crate::controls::no_focus_on_click(
                crate::controls::button_frame(
                    "search-copy-link",
                    crate::controls::ButtonKind::Secondary,
                    true,
                    colors,
                )
                .flex_none()
                .px(SPACE_5)
                .aria_label(label.clone())
                .tooltip(crate::reactions::tooltip_shared(label))
                .debug_selector(|| "search-copy-link".into()),
            )
            .child(crate::copy_feedback::glyph(
                &key,
                IconName::Link,
                m::ICON_SIZE_MD,
                colors.text,
                cx.theme().status().success,
                cx,
            ))
            .children(crate::copy_feedback::live_region(&key, cx));
            crate::controls::on_activate(button, cx, |this, _, cx| {
                this.copy_link(cx);
            })
        });
        let held = hit.is_some();
        if !held {
            lines = lines.child(
                div()
                    .debug_selector(|| "search-preview-empty".into())
                    .px(SPACE_6)
                    .py(SPACE_4)
                    .text_size(font_size_sm())
                    .text_color(colors.text_muted)
                    .child(t!(cx, "search-context-empty").into_owned()),
            );
        }
        let close = {
            let this = cx.entity();
            crate::controls::no_focus_on_click(crate::controls::icon_button(
                "search-context-close",
                IconName::X,
                t!(cx, "close-label").into_owned(),
                colors,
                move |_, cx| this.update(cx, |p, cx| p.close_context(cx)),
            ))
            .debug_selector(|| "search-context-close".into())
        };
        div()
            .id("search-preview")
            .debug_selector(|| "search-preview".into())
            .flex()
            .flex_col()
            .flex_none()
            .w(width)
            .h_full()
            .bg(colors.surface_background)
            .border_l(themes::metrics::border_width_hairline())
            .border_color(colors.border)
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(SPACE_3)
                    .flex_none()
                    .min_h(SPACE_10)
                    .pl(SPACE_6)
                    .pr(SPACE_5)
                    .py(SPACE_3)
                    .border_b(themes::metrics::border_width_hairline())
                    .border_color(tokens.border_subtle)
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .flex_1()
                            .min_w_0()
                            .child(
                                div()
                                    .text_size(font_size_lg())
                                    .font_weight(font_weight_bold())
                                    .child(t!(cx, "search-in-context").into_owned()),
                            )
                            .child(
                                div()
                                    .truncate()
                                    .text_size(font_size_xs())
                                    .text_color(tokens.text_subtle)
                                    .when(held, |d| d.child(self.preview_where.clone())),
                            ),
                    )
                    .child(close),
            )
            .child(lines)
            .when(held, |d| {
                d.child(
                    div()
                        .flex()
                        .flex_none()
                        .gap(SPACE_4)
                        .px(SPACE_6)
                        .pt(SPACE_5)
                        .pb(SPACE_6)
                        .border_t(themes::metrics::border_width_hairline())
                        .border_color(tokens.border_subtle)
                        .child(jump)
                        .children(copy),
                )
            })
    }
}

/// The aria label of a filter button: what it filters by.
fn filter_label(prefix: &str, l: &Localizer) -> String {
    let what = match prefix {
        "in:" => t!(l, "search-filter-in"),
        "from:" => t!(l, "search-filter-from"),
        "before:" => t!(l, "search-filter-before"),
        "after:" => t!(l, "search-filter-after"),
        _ => t!(l, "search-filter-has"),
    };
    what.into_owned()
}

/// The count line over the hits: "N results", and where they came from when
/// the server answered too ("24 results · 18 from the server, 6 from your
/// local cache").
pub fn results_count_label(r: &SearchResults, l: &Localizer) -> String {
    let total = r.rows.len() + r.remote.len();
    if r.remote.is_empty() {
        results_label(total, l)
    } else {
        t!(
            l,
            "search-results-sources",
            count = total,
            server = r.remote.len(),
            local = r.rows.len()
        )
        .into_owned()
    }
}

/// "1 result" / "N results" in the active language.
pub fn results_label(n: usize, l: &Localizer) -> String {
    t!(l, "search-results", count = n).into_owned()
}

fn open_event(t: &SearchTarget) -> SearchPanelEvent {
    match t {
        SearchTarget::Message(id) => SearchPanelEvent::Open(id.clone()),
        SearchTarget::Conversation(c) => SearchPanelEvent::OpenConversation(c.clone()),
        SearchTarget::Person(u) => SearchPanelEvent::OpenPerson(u.clone()),
    }
}

fn note(text: &str, color: gpui::Hsla) -> gpui::Div {
    div()
        .px(SPACE_6)
        .py(SPACE_2)
        .text_size(font_size_xs())
        .text_color(color)
        .child(text.to_string())
}
