//! GPUI-free message-timeline logic: grouping, time formatting, relative
//! times and the day and "New" dividers. Pure functions over loaded messages,
//! shared by every client.

use std::borrow::Cow;

use i18n::{HourCycle, Localizer};
use jiff::{Timestamp, civil::Date, tz::TimeZone};
use settings::Clock;

use crate::{
    ClientMsgId, ConversationId, DeliveryState, Member, Message, MessageId, MessageTs,
    MessageWindow, UserId, WorkspaceState,
};

/// Consecutive messages from one author within this many seconds share a header.
pub const GROUP_WINDOW_SECS: i64 = 5 * 60;

/// Whole seconds of a message timestamp.
pub fn secs(ts: &MessageTs) -> Option<i64> {
    ts.0.split('.').next()?.parse().ok()
}

/// Whether `cur` continues the group started above it (same author, <= 5 min
/// apart). An unconfirmed row (pending or failed) sits below confirmed rows
/// the server stamped later than its local ts, so a negative gap joins too.
/// Nothing continues a notice: it has no header to group under. A reply also
/// sent to the channel carries its own context line, so it starts a group and
/// no message is grouped under it.
pub fn continues(prev: &Message, cur: &Message) -> bool {
    if prev.notice || prev.broadcast || cur.broadcast {
        return false;
    }
    match (&prev.author, &cur.author) {
        (Some(a), Some(b)) if a == b => {}
        _ => return false,
    }
    let local = cur.state != DeliveryState::Delivered;
    match (secs(&prev.id.ts), secs(&cur.id.ts)) {
        (Some(p), Some(c)) => c - p <= GROUP_WINDOW_SECS && (local || c >= p),
        _ => false,
    }
}

/// A provider notice (such as "Alice started a call") has no header and no
/// avatar: it renders as a plain muted line. An authorless message that is not
/// a notice (a webhook post) keeps its header.
pub fn headerless(m: &Message) -> bool {
    m.notice
}

/// For each message, whether it renders without a header: grouped under the
/// previous one, or a system line.
pub fn group_flags(msgs: &[Message]) -> Vec<bool> {
    (0..msgs.len())
        .map(|i| headerless(&msgs[i]) || (i > 0 && continues(&msgs[i - 1], &msgs[i])))
        .collect()
}

/// The time of day in `tz` for the active language and `clock`; empty when `ts` is not a timestamp.
pub fn format_time(ts: &MessageTs, clock: Clock, tz: &TimeZone, l: &Localizer) -> String {
    let Some(t) = secs(ts).and_then(|s| Timestamp::from_second(s).ok()) else {
        return String::new();
    };
    l.time(t, tz, hour_cycle(clock))
}

/// The i18n clock choice for the `messages.clock` setting.
pub fn hour_cycle(clock: Clock) -> HourCycle {
    match clock {
        Clock::H24 => HourCycle::H24,
        Clock::H12 => HourCycle::H12,
    }
}

/// Date and time for lists that span days.
pub fn format_date_time(ts: &MessageTs, clock: Clock, tz: &TimeZone, l: &Localizer) -> String {
    let Some(t) = secs(ts).and_then(|s| Timestamp::from_second(s).ok()) else {
        return String::new();
    };
    l.date_time(t, tz, hour_cycle(clock))
}

/// "just now", "5 minutes ago", ... for `then` as seen at `now` (Unix seconds).
pub fn relative_time(then: i64, now: i64, l: &Localizer) -> String {
    match (Timestamp::from_second(then), Timestamp::from_second(now)) {
        (Ok(then), Ok(now)) => l.relative(then, now),
        _ => String::new(),
    }
}

/// Which relative time the latest reply of `m` reads as at `now`: its text
/// changes only when this does. `None` without a readable latest reply.
pub fn latest_step(m: &Message, now: i64) -> Option<(&'static str, i64)> {
    let then = m.latest_reply.as_ref().and_then(secs)?;
    match (Timestamp::from_second(then), Timestamp::from_second(now)) {
        (Ok(then), Ok(now)) => Some(Localizer::relative_step(then, now)),
        _ => None,
    }
}

/// The Unix second at which the relative time of the latest reply of `m`
/// next reads differently (the next minute, hour or day step after `now`).
/// `None` without a readable latest reply.
pub fn next_latest_change(m: &Message, now: i64) -> Option<i64> {
    let then = m.latest_reply.as_ref().and_then(secs)?;
    let elapsed = now.saturating_sub(then).max(0);
    let step = match elapsed {
        ..60 => 60,
        60..3600 => 3600.min((elapsed / 60 + 1) * 60),
        3600..86400 => 86400.min((elapsed / 3600 + 1) * 3600),
        _ => (elapsed / 86400 + 1) * 86400,
    };
    Some(then.saturating_add(step))
}

/// Which day a day divider names, relative to the clock at computation time.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DayLabel {
    Today,
    Yesterday,
    /// Any other day, shown as a localised medium date.
    On(i64),
}

/// What is drawn above one message row.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct Lead {
    pub day: Option<DayLabel>,
    pub new: bool,
}

/// What a host lays out for one message row: the dividers above it and
/// whether it renders without a header.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub struct RowLayout {
    pub lead: Lead,
    /// Grouped under the row above, or a system line (see [`group_flags`]).
    pub grouped: bool,
}

/// What sits above the first row (or in its place when there are none).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum TopEdge {
    /// Nothing: the first page has not landed yet but rows are held.
    None,
    /// The first page is in flight.
    Loading,
    /// The first page failed (offer a retry).
    Failed,
    /// History arrived and holds nothing.
    Empty,
    /// Older history exists above the window.
    LoadOlder,
    /// An older page is being fetched.
    LoadingOlder,
    /// The start of history: the conversation intro.
    Intro,
}

/// The history requests of one conversation, as the reducer tracks them.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub struct HistoryStatus {
    /// The first page is being fetched.
    pub pending: bool,
    /// The first page failed and has not been retried.
    pub failed: bool,
    /// An older page is in flight.
    pub loading_older: bool,
}

/// The history requests of `c` in `s`.
pub fn history_status(s: &WorkspaceState, c: &ConversationId) -> HistoryStatus {
    HistoryStatus {
        pending: s.is_history_pending(c),
        failed: s.history_failed(c),
        loading_older: s.is_loading_older(c),
    }
}

/// The layout of a window: one [`RowLayout`] per message and the top edge.
///
/// `marker` is the read marker the conversation was opened with. With older
/// history unloaded the first unread message is not known until the window
/// reaches the marker, so no "New" divider is drawn before that. Pure, so a
/// host runs it when the window, the marker or the local day changes, not per
/// frame.
pub fn layout(
    w: Option<&MessageWindow>,
    h: HistoryStatus,
    marker: Option<&MessageTs>,
    me: Option<&UserId>,
    tz: &TimeZone,
    now: i64,
) -> (Vec<RowLayout>, TopEdge) {
    let Some(w) = w else {
        return (Vec::new(), first_page_edge(h));
    };
    let msgs = w.messages();
    let reached =
        !w.has_more_before() || marker.is_some_and(|r| msgs.first().is_some_and(|m| m.id.ts <= *r));
    let leads = compute(msgs, tz, now, marker.filter(|_| reached), me);
    let rows = leads
        .into_iter()
        .enumerate()
        .map(|(i, lead)| RowLayout {
            lead,
            grouped: headerless(&msgs[i]) || (i > 0 && continues(&msgs[i - 1], &msgs[i])),
        })
        .collect();
    let top = if !w.is_loaded() {
        if msgs.is_empty() {
            first_page_edge(h)
        } else {
            // A live message before the first page is not the start of history.
            TopEdge::None
        }
    } else if msgs.is_empty() {
        TopEdge::Empty
    } else if !w.has_more_before() {
        TopEdge::Intro
    } else if h.loading_older {
        TopEdge::LoadingOlder
    } else {
        TopEdge::LoadOlder
    };
    (rows, top)
}

fn first_page_edge(h: HistoryStatus) -> TopEdge {
    if h.failed && !h.pending {
        TopEdge::Failed
    } else {
        TopEdge::Loading
    }
}

/// The local civil date of `secs` in `tz` (changes at local midnight).
pub fn local_day(secs: i64, tz: &TimeZone) -> Option<Date> {
    local_date(secs, tz)
}

/// The Unix second of the next local midnight after `secs` in `tz`, when the
/// day labels ("Today", "Yesterday") move on.
pub fn next_midnight(secs: i64, tz: &TimeZone) -> Option<i64> {
    let next = local_date(secs, tz)?.tomorrow().ok()?;
    Some(tz.to_timestamp(next.at(0, 0, 0, 0)).ok()?.as_second())
}

fn local_date(secs: i64, tz: &TimeZone) -> Option<Date> {
    Some(
        Timestamp::from_second(secs)
            .ok()?
            .to_zoned_datetime(tz.clone())
            .date(),
    )
}

/// The dividers of `msgs`, one entry per message.
///
/// A day divider sits above the first message of each local day in `tz`
/// (civil dates, so DST shifts and zone offsets cannot split or merge a day).
/// The "New" divider sits above the first message after `read` that is
/// delivered and not the user's own; there is none without a marker.
pub fn compute(
    msgs: &[Message],
    tz: &TimeZone,
    now_secs: i64,
    read: Option<&MessageTs>,
    me: Option<&UserId>,
) -> Vec<Lead> {
    let today = local_date(now_secs, tz);
    let yesterday = today.and_then(|d| d.yesterday().ok());
    let mut out = Vec::with_capacity(msgs.len());
    let mut prev: Option<Date> = None;
    let mut new_done = read.is_none();
    for m in msgs {
        let mut lead = Lead::default();
        if let Some(s) = secs(&m.id.ts)
            && let Some(d) = local_date(s, tz)
        {
            // An unconfirmed row at the bottom may carry an older local day:
            // it never draws a divider out of order.
            let behind = m.state != DeliveryState::Delivered && prev.is_some_and(|p| d < p);
            if behind {
                out.push(lead_new(&mut new_done, read, m, me));
                continue;
            }
            if prev != Some(d) {
                lead.day = Some(if Some(d) == today {
                    DayLabel::Today
                } else if Some(d) == yesterday {
                    DayLabel::Yesterday
                } else {
                    DayLabel::On(s)
                });
            }
            prev = Some(d);
        }
        lead.new = lead_new(&mut new_done, read, m, me).new;
        out.push(lead);
    }
    out
}

/// The "New" part of a row's lead: the first delivered message after `read`
/// that is not the user's own.
fn lead_new(done: &mut bool, read: Option<&MessageTs>, m: &Message, me: Option<&UserId>) -> Lead {
    let mut lead = Lead::default();
    if !*done
        && let Some(r) = read
        && m.id.ts > *r
        && m.state == DeliveryState::Delivered
        && !(m.author.is_some() && m.author.as_ref() == me)
    {
        lead.new = true;
        *done = true;
    }
    lead
}

/// Which day `secs` falls on relative to `now_secs`: today, yesterday or its
/// date. `None` when the timestamp or the clock cannot be read.
pub fn day_label(secs: i64, tz: &TimeZone, now_secs: i64) -> Option<DayLabel> {
    let d = local_date(secs, tz)?;
    let today = local_date(now_secs, tz);
    let yesterday = today.and_then(|d| d.yesterday().ok());
    Some(if Some(d) == today {
        DayLabel::Today
    } else if Some(d) == yesterday {
        DayLabel::Yesterday
    } else {
        DayLabel::On(secs)
    })
}

/// The first instant of local day `date` in `tz`, as the timestamp a jump
/// asks the source for (`<seconds>.000000`). A day whose midnight does not
/// exist (a DST gap) starts at the zone's first instant of that day.
pub fn start_of_day_ts(date: Date, tz: &TimeZone) -> Option<MessageTs> {
    let start = date
        .to_zoned_datetime(tz.clone())
        .ok()?
        .start_of_day()
        .ok()?;
    Some(MessageTs(std::sync::Arc::from(format!(
        "{}.000000",
        start.timestamp().as_second()
    ))))
}

/// The quick jump targets for `today`: yesterday, seven days back and the
/// same day one month back (clamped to the month's end).
pub fn quick_dates(today: Date) -> [Date; 3] {
    [
        today.yesterday().unwrap_or(today),
        today
            .checked_sub(jiff::Span::new().days(7))
            .unwrap_or(today),
        today
            .checked_sub(jiff::Span::new().months(1))
            .unwrap_or(today),
    ]
}

// ---------- row identity and text ----------
//
// The words and names a timeline row carries, from the core catalog
// (`i18n/*.ftl`), so the desktop and the phone apps read the same ones.

/// What a row is, across its life: the client id while it has one (a sent
/// message keeps it when the server confirms it under its own ts), else the
/// message id. The list edits follow keys, so a confirmation updates the row
/// in place instead of removing one row and inserting another.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum RowKey {
    Client(ClientMsgId),
    Id(MessageId),
}

/// The [`RowKey`] of `m`.
pub fn row_key(m: &Message) -> RowKey {
    match &m.client_msg_id {
        Some(c) => RowKey::Client(c.clone()),
        None => RowKey::Id(m.id.clone()),
    }
}

/// One entry of the flat timeline a host draws: the dividers and the message
/// rows, in drawing order.
#[derive(Clone, Copy, Debug)]
pub enum Item<'a> {
    /// A day divider; `date` is the local civil day it names.
    Day { date: Date, label: DayLabel },
    /// The "New" divider.
    New,
    /// A message row.
    Message { m: &'a Message, layout: RowLayout },
}

impl Item<'_> {
    /// The identity of this entry across window changes.
    pub fn key(&self) -> ItemKey {
        match self {
            Item::Day { date, .. } => ItemKey::Day(*date),
            Item::New => ItemKey::New,
            Item::Message { m, .. } => ItemKey::Row(row_key(m)),
        }
    }
}

/// What an [`Item`] is, across its life. A day keeps its key when its label
/// moves on (Today to Yesterday); a sent row keeps its client key when the
/// server confirms it.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum ItemKey {
    Day(Date),
    New,
    Row(RowKey),
}

impl std::fmt::Display for ItemKey {
    /// `d/2023-11-14`, `new`, `c/<client_msg_id>` or `m/<ts>`: never a raw ts.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ItemKey::Day(d) => write!(f, "d/{d}"),
            ItemKey::New => f.write_str("new"),
            ItemKey::Row(RowKey::Client(c)) => write!(f, "c/{}", c.0),
            ItemKey::Row(RowKey::Id(id)) => write!(f, "m/{}", id.ts.0),
        }
    }
}

/// The flat timeline of `msgs` from their `rows` (see [`layout`]): above each
/// message its day divider, then its "New" divider, then the row itself. A
/// message without a row (the layout is not yet recomputed) gets the default
/// one. The conversation intro and the top edge are not items: the host adds
/// them. Borrows the messages.
pub fn items<'a>(msgs: &'a [Message], rows: &[RowLayout], tz: &TimeZone) -> Vec<Item<'a>> {
    let dividers = rows
        .iter()
        .filter(|r| r.lead.day.is_some() || r.lead.new)
        .count();
    let mut out = Vec::with_capacity(msgs.len() + dividers);
    for (ix, m) in msgs.iter().enumerate() {
        let row = rows.get(ix).copied().unwrap_or_default();
        if let Some(label) = row.lead.day
            && let Some(date) = secs(&m.id.ts).and_then(|s| local_day(s, tz))
        {
            out.push(Item::Day { date, label });
        }
        if row.lead.new {
            out.push(Item::New);
        }
        out.push(Item::Message { m, layout: row });
    }
    debug_assert!(
        {
            let mut seen = std::collections::HashSet::with_capacity(out.len());
            out.iter().all(|i| seen.insert(i.key()))
        },
        "timeline item keys must be unique"
    );
    out
}

/// The earliest future moment a clock-derived text of `w` changes: a status
/// expiry among its authors (`member` resolves one), a thread summary's next
/// relative time step (with `threads`) or the next local midnight.
pub fn next_change<'a>(
    w: &MessageWindow,
    member: impl Fn(&UserId) -> Option<&'a Member>,
    threads: bool,
    now: i64,
    tz: &TimeZone,
) -> Option<i64> {
    let status = w
        .messages()
        .iter()
        .filter_map(|m| m.author.as_ref())
        .filter_map(&member)
        .filter_map(|mem| mem.status.as_ref()?.expires)
        .filter(|e| *e > now)
        .min();
    // "Last reply 5 minutes ago" moves on at the next minute, hour or day
    // step of the summaries shown.
    let summary = if threads {
        w.messages()
            .iter()
            .filter(|m| crate::threads::has_summary(m))
            .filter_map(|m| next_latest_change(m, now))
            .filter(|at| *at > now)
            .min()
    } else {
        None
    };
    // The day dividers say "Today" and "Yesterday": they move at the next
    // local midnight (only with messages, so an empty pane sets no timer).
    let midnight = if w.messages().is_empty() {
        None
    } else {
        next_midnight(now, tz)
    };
    status.into_iter().chain(summary).chain(midnight).min()
}

/// The title of the error shown when the first page fails to load.
pub fn load_error_title(l: &Localizer) -> Cow<'_, str> {
    l.format("i18n", "timeline-load-error-title", None)
}

/// The hint under [`load_error_title`].
pub fn load_error_hint(l: &Localizer) -> Cow<'_, str> {
    l.format("i18n", "timeline-load-error-hint", None)
}

/// The label of the retry button of that error.
pub fn retry_text(l: &Localizer) -> Cow<'_, str> {
    l.format("i18n", "timeline-retry", None)
}

/// The text of a day divider.
pub fn day_text(day: DayLabel, tz: &TimeZone, l: &Localizer) -> String {
    match day {
        DayLabel::Today => l.format("i18n", "timeline-day-today", None).into_owned(),
        DayLabel::Yesterday => l
            .format("i18n", "timeline-day-yesterday", None)
            .into_owned(),
        DayLabel::On(s) => Timestamp::from_second(s)
            .map(|t| l.date(t, tz))
            .unwrap_or_default(),
    }
}

/// The label of the "New" divider.
pub fn new_divider_text(l: &Localizer) -> Cow<'_, str> {
    l.format("i18n", "timeline-new-divider", None)
}

/// The marker after a message that was edited.
pub fn edited_text(l: &Localizer) -> Cow<'_, str> {
    l.format("i18n", "message-edited", None)
}

/// The line of a conversation with no messages.
pub fn empty_text(l: &Localizer) -> Cow<'_, str> {
    l.format("i18n", "timeline-empty", None)
}

/// The line shown while the first page loads.
pub fn loading_text(l: &Localizer) -> Cow<'_, str> {
    l.format("i18n", "timeline-loading", None)
}

/// The heading of a channel's intro; `name` is the channel written as `#name`.
pub fn channel_intro_heading<'a>(name: &str, l: &'a Localizer) -> Cow<'a, str> {
    let mut args = i18n::FluentArgs::new();
    args.set("name", name.to_string());
    l.format("i18n", "timeline-channel-intro", Some(&args))
}

/// The line under a channel's intro heading.
pub fn channel_intro_detail(l: &Localizer) -> Cow<'_, str> {
    l.format("i18n", "timeline-channel-intro-detail", None)
}

/// The line under the intro of a conversation with one person.
pub fn direct_intro_line<'a>(name: &str, l: &'a Localizer) -> Cow<'a, str> {
    let mut args = i18n::FluentArgs::new();
    args.set("name", name.to_string());
    l.format("i18n", "timeline-intro", Some(&args))
}

/// The line under the intro of a group conversation.
pub fn group_intro_line<'a>(name: &str, l: &'a Localizer) -> Cow<'a, str> {
    let mut args = i18n::FluentArgs::new();
    args.set("name", name.to_string());
    l.format("i18n", "timeline-intro-group", Some(&args))
}

/// The line under the intro of a conversation with yourself.
pub fn self_intro_line(l: &Localizer) -> Cow<'_, str> {
    l.format("i18n", "timeline-intro-self", None)
}

/// "N people and you", under the name of a group's intro.
pub fn group_intro_count(others: usize, l: &Localizer) -> Cow<'_, str> {
    let mut args = i18n::FluentArgs::new();
    args.set("count", others);
    l.format("i18n", "timeline-intro-group-count", Some(&args))
}

/// The words of a conversation's intro: a heading and the line under it.
/// Buttons and avatars are the client's.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Intro {
    pub title: String,
    pub line: String,
}

/// The intro of conversation `c`. A channel reads "This is the start of
/// #name" and a hint; a direct message, group or self conversation shows its
/// name as the header does and its own line. Without the workspace state the
/// name falls back to the conversation's own.
pub fn intro_text(state: Option<&WorkspaceState>, c: &crate::Conversation, l: &Localizer) -> Intro {
    use crate::ConversationKind as K;
    if matches!(c.kind, K::Channel | K::PrivateChannel) {
        let hashed = format!("#{}", c.name);
        return Intro {
            title: channel_intro_heading(&hashed, l).into_owned(),
            line: channel_intro_detail(l).into_owned(),
        };
    }
    let Some(state) = state else {
        let title = c.name.to_string();
        let line = direct_intro_line(&title, l).into_owned();
        return Intro { title, line };
    };
    let index = if c.kind == K::Group && crate::sidebar::group_member_names(state, c).is_none() {
        crate::sidebar::MemberIndex::build(state)
    } else {
        crate::sidebar::MemberIndex::default()
    };
    let title = crate::sidebar::label_text(
        &crate::sidebar::conversation_label(state, &index, c),
        &crate::sidebar::unknown_name(l),
    )
    .to_string();
    let own = c.kind == K::Direct && c.peer.is_some() && c.peer == state.self_user;
    let line = if own {
        self_intro_line(l).into_owned()
    } else if c.kind == K::Group {
        group_intro_line(&title, l).into_owned()
    } else {
        direct_intro_line(&title, l).into_owned()
    };
    Intro { title, line }
}

/// A button of a conversation's intro.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum IntroAction {
    AddPeople,
    SetTopic,
    Profile,
    Share,
}

impl IntroAction {
    /// The button's label.
    pub fn label(self, l: &Localizer) -> Cow<'_, str> {
        match self {
            Self::AddPeople => l.format("i18n", "timeline-intro-add-people", None),
            Self::SetTopic => l.format("i18n", "timeline-intro-set-topic", None),
            Self::Profile => l.format("i18n", "timeline-intro-profile", None),
            Self::Share => l.format("i18n", "timeline-intro-share", None),
        }
    }
}

/// "1 reply" or "N replies".
pub fn replies_text(count: u32, l: &Localizer) -> Cow<'_, str> {
    let mut args = i18n::FluentArgs::new();
    args.set("count", count);
    l.format("i18n", "thread-replies", Some(&args))
}

/// The offline banner's line for `queued` messages waiting to send.
pub fn offline_queued_text(queued: usize, l: &Localizer) -> Cow<'_, str> {
    let mut args = i18n::FluentArgs::new();
    args.set("count", queued as i64);
    l.format("i18n", "offline-queued", Some(&args))
}

/// Best available display name for an author. An id the directory has not
/// resolved yet is never shown raw: it reads as the neutral placeholder. The
/// member's name is shared, not copied: rows ask for it every frame.
pub fn author_name(member: Option<&Member>, l: &Localizer) -> std::sync::Arc<str> {
    match member.and_then(crate::sidebar::best_name) {
        Some(n) => n,
        None => crate::sidebar::unknown_name(l).into(),
    }
}

/// Display name of a user (reply and reaction lists), or the neutral
/// placeholder while the member is unresolved. Uses
/// [`best_name`](crate::sidebar::best_name).
pub fn user_name(member: Option<&Member>, l: &Localizer) -> String {
    member
        .and_then(crate::sidebar::best_name)
        .map(|n| n.to_string())
        .unwrap_or_else(|| crate::sidebar::unknown_name(l))
}

/// The accessible name of a message row: its author, or for a notice (which
/// shows no author) its text. Generic over the string type so a caller that
/// holds the author shared (a GPUI `SharedString`, an `Arc<str>`) gets a
/// refcount clone, not a copy.
pub fn row_name<T: Clone + From<std::sync::Arc<str>>>(m: &Message, author: &T) -> T {
    if m.notice {
        T::from(m.plain.clone())
    } else {
        author.clone()
    }
}

/// The line under a message that could not be sent.
pub fn not_sent_text(l: &Localizer) -> Cow<'_, str> {
    l.format("i18n", "message-not-sent", None)
}

/// The warning after [`not_sent_text`] when a send was cut short by quitting
/// ([`crate::RESTART_REASON`]) and may have gone through; `None` for any
/// other state.
pub fn failed_note<'a>(state: &DeliveryState, l: &'a Localizer) -> Option<Cow<'a, str>> {
    matches!(state, DeliveryState::Failed(r) if r == crate::RESTART_REASON)
        .then(|| l.format("i18n", "message-failed-maybe-sent", None))
}

/// The line under a private reply.
pub fn ephemeral_text(l: &Localizer) -> Cow<'_, str> {
    l.format("i18n", "message-ephemeral", None)
}

/// The context line above a thread reply also sent to the channel; `snippet`
/// is the start of the thread's root, when it is known and not empty.
pub fn broadcast_context_text(snippet: Option<&str>, l: &Localizer) -> String {
    match snippet.filter(|s| !s.is_empty()) {
        Some(s) => {
            let mut args = i18n::FluentArgs::new();
            args.set("snippet", s.to_string());
            l.format("i18n", "timeline-broadcast-context", Some(&args))
                .into_owned()
        }
        None => l
            .format("i18n", "timeline-broadcast-context-bare", None)
            .into_owned(),
    }
}

/// Whether `m` mentions `me` by name.
pub fn mentions_user(m: &Message, me: Option<&UserId>) -> bool {
    me.is_some_and(|me| {
        m.mentions
            .iter()
            .any(|x| matches!(x, crate::Mention::User(u) if u == me))
    })
}

/// Longest preview text, in characters, before it is cut with an ellipsis.
pub const PREVIEW_CHARS: usize = 160;

/// The plain text of `m` on one line, at most [`PREVIEW_CHARS`] characters:
/// an "All unreads" preview, a search hit in context or a broadcast reply's
/// root snippet.
pub fn preview_text(
    parser: &dyn crate::ContentParser,
    m: &Message,
    groups: &crate::UserGroups,
) -> String {
    let plain = parser.parse_text(&m.text).plain_text();
    // A label-less group token reads as its id; show the handle.
    let plain = crate::resolve_group_text(&plain, &m.mentions, groups);
    let flat = plain.split_whitespace().collect::<Vec<_>>().join(" ");
    let mut text: String = flat.chars().take(PREVIEW_CHARS).collect();
    if flat.chars().count() > PREVIEW_CHARS {
        text.push('\u{2026}');
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    fn date(y: i16, m: i8, d: i8) -> Date {
        Date::new(y, m, d).unwrap()
    }

    fn en() -> Localizer {
        Localizer::new(vec!["en".parse().unwrap()], &[]).unwrap()
    }

    #[test]
    fn only_a_send_cut_short_by_quitting_adds_the_maybe_sent_note() {
        let l = en();
        assert_eq!(not_sent_text(&l), "Not sent.");
        assert!(failed_note(&DeliveryState::Delivered, &l).is_none());
        assert!(failed_note(&DeliveryState::Failed("HTTP 500".into()), &l).is_none());
        let note = failed_note(&DeliveryState::Failed(crate::RESTART_REASON.into()), &l);
        assert!(note.is_some_and(|n| !n.contains("may have been sent; check")));
    }

    #[test]
    fn the_broadcast_line_quotes_the_root_or_stays_bare() {
        let l = en();
        assert_eq!(
            broadcast_context_text(Some("the root"), &l),
            "Replied to a thread: the root"
        );
        assert_eq!(broadcast_context_text(Some(""), &l), "Replied to a thread");
        assert_eq!(broadcast_context_text(None, &l), "Replied to a thread");
    }

    #[test]
    fn start_of_day_is_local_midnight_in_the_zone() {
        // 2024-03-10: America/New_York springs forward at 02:00 (UTC-5 to -4),
        // so the day starts at 05:00 UTC and is 23 hours long.
        let ny = TimeZone::get("America/New_York").unwrap();
        let ts = start_of_day_ts(date(2024, 3, 10), &ny).unwrap();
        assert_eq!(&*ts.0, "1710046800.000000");
        // The next day starts 23 hours later, at 04:00 UTC.
        let next = start_of_day_ts(date(2024, 3, 11), &ny).unwrap();
        assert_eq!(&*next.0, "1710129600.000000");
        // UTC is plain midnight.
        let utc = start_of_day_ts(date(2024, 3, 10), &TimeZone::UTC).unwrap();
        assert_eq!(&*utc.0, "1710028800.000000");
    }

    #[test]
    fn start_of_day_survives_a_midnight_gap() {
        // America/Sao_Paulo skipped 00:00 on 2018-11-04 (DST began at
        // midnight): the day starts at 01:00 local (03:00 UTC).
        let sp = TimeZone::get("America/Sao_Paulo").unwrap();
        let ts = start_of_day_ts(date(2018, 11, 4), &sp).unwrap();
        assert_eq!(&*ts.0, "1541300400.000000");
    }

    #[test]
    fn quick_dates_are_yesterday_a_week_and_a_month_back() {
        assert_eq!(
            quick_dates(date(2024, 3, 15)),
            [date(2024, 3, 14), date(2024, 3, 8), date(2024, 2, 15)]
        );
        // A month back clamps to the shorter month's end.
        assert_eq!(quick_dates(date(2024, 3, 31))[2], date(2024, 2, 29));
        assert_eq!(
            quick_dates(date(2024, 1, 3)),
            [date(2024, 1, 2), date(2023, 12, 27), date(2023, 12, 3)]
        );
    }
}
