//! The cross-workspace views: Activity (its Unreads and Mentions tabs) and
//! "All scheduled". Each row names its workspace; opening one is the host's job.

use std::collections::{HashMap, HashSet};
use std::ops::Range;
use std::sync::Arc;

use domain::{ConversationId, ConversationKind, LocalScheduleState, MessageId, ScheduleId};
use gpui::{
    App, Context, Entity, EventEmitter, FocusHandle, Focusable, HighlightStyle, Hsla, IntoElement,
    KeyDownEvent, Pixels, Render, SharedString, StyledText, Subscription, Window, div, prelude::*,
};
use i18n::Translate as _;
use settings::WorkspaceKey;
use themes::{ActiveTheme, parla_tokens};

use crate::give_way::GiveWay;
use crate::message_row::PreviewLine;
use crate::saved_view::list_note;
use crate::send_later::SendLaterConfig;

mod activity;
mod later;
pub use activity::{ActivityCard, ActivityRow, activity_card};
pub use later::{LaterGroup, LaterItem, LaterRow, later_aside_fits, later_groups};

gpui::actions!(workspace, [AllUnreads, AllMentions, AllScheduled]);

/// Key context of the views.
pub const KEY_CONTEXT: &str = "AggregateView";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AggregateKind {
    Unreads,
    Mentions,
    Scheduled,
    /// The provider's activity feed (the All tab).
    Activity,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AggregateTarget {
    Conversation(ConversationId),
    Message(MessageId),
    /// The thread under this root message.
    Thread(MessageId),
    Schedule(ScheduleId),
}

/// The rows as filtered, the workspaces before filtering and the tab counts.
type ViewRead = (
    Vec<AggregateEntry>,
    Vec<WorkspaceTag>,
    (usize, usize, Option<usize>),
);

/// The workspace a row belongs to.
#[derive(Clone, Debug, PartialEq)]
pub struct WorkspaceTag {
    pub key: WorkspaceKey,
    pub name: SharedString,
    pub accent: Option<Hsla>,
}

/// An unread conversation of some workspace.
#[derive(Clone, Debug, PartialEq)]
pub struct UnreadItem {
    pub workspace: WorkspaceTag,
    pub conversation: ConversationId,
    pub label: SharedString,
    /// Channel or direct message: picks the group header's icon.
    pub kind: ConversationKind,
    /// The user muted the conversation: its badge is drawn grey.
    pub muted: bool,
    pub unread: bool,
    pub mentions: u32,
    /// Newest message, to mark the conversation read up to it.
    pub latest: Option<domain::MessageTs>,
    /// Where the user read up to (keys the previews).
    pub last_read: Option<domain::MessageTs>,
}

/// A held message that mentions the user.
#[derive(Clone, Debug, PartialEq)]
pub struct MentionLine {
    pub id: MessageId,
    pub author: SharedString,
    pub text: SharedString,
}

/// A conversation with mentions and the held messages that carry them
/// (none for a lean workspace or one whose window was dropped).
#[derive(Clone, Debug, PartialEq)]
pub struct MentionItem {
    pub row: UnreadItem,
    pub messages: Vec<MentionLine>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ScheduledItem {
    pub workspace: WorkspaceTag,
    pub id: ScheduleId,
    pub conversation: SharedString,
    pub text: SharedString,
    pub post_at: i64,
    pub local: bool,
    pub state: Option<LocalScheduleState>,
}

/// What the views need from the manager, so `components` does not depend on `parla`.
pub trait AggregateSource {
    fn unreads(&self, cx: &App) -> Vec<UnreadItem>;
    fn mentions(&self, cx: &App) -> Vec<MentionItem>;
    fn scheduled(&self, cx: &App) -> Vec<ScheduledItem>;
    /// Marks each listed conversation read at its newest message.
    fn mark_all_read(&mut self, cx: &mut App);
    /// Marks one conversation read at `latest`, the newest message its row showed.
    fn mark_read(
        &mut self,
        workspace: &WorkspaceKey,
        conversation: &ConversationId,
        latest: domain::MessageTs,
        cx: &mut App,
    );
    /// Unread messages held for a conversation; `None` when none are held.
    fn unread_count(
        &self,
        _workspace: &WorkspaceKey,
        _conversation: &domain::ConversationId,
        _cx: &App,
    ) -> Option<domain::HeldUnread> {
        None
    }
    /// The newest held unread messages of a conversation, oldest first and
    /// bounded; none when it is not held. Read only for shown rows, and
    /// again only when the row's newest or read marker changes.
    fn previews(
        &self,
        _workspace: &WorkspaceKey,
        _conversation: &ConversationId,
        _cx: &App,
    ) -> Vec<PreviewLine> {
        Vec::new()
    }
    /// Every workspace's saved ("Later") items, in workspace order, for the
    /// aside beside All unreads.
    fn later(&self, _cx: &App) -> Vec<LaterItem> {
        Vec::new()
    }
    /// Asks every workspace to load its saved list (All unreads opened).
    fn load_later(&mut self, _cx: &mut App) {}
    /// Some workspace's provider has an activity feed (shows the All tab).
    fn has_activity(&self, _cx: &App) -> bool {
        false
    }
    /// Every workspace's feed items, in workspace order.
    fn activity(&self, _cx: &App) -> Vec<ActivityRow> {
        Vec::new()
    }
    /// How many feed items are unread, without building the rows (the All tab
    /// count the other views show).
    fn activity_unread(&self, cx: &App) -> usize {
        self.activity(cx).iter().filter(|r| r.unread).count()
    }
    /// Asks every workspace with a feed to load it (the All tab opened).
    fn load_activity(&mut self, _cx: &mut App) {}
    /// Marks one feed item read in its workspace.
    fn mark_activity_read(&mut self, _workspace: &WorkspaceKey, _key: &Arc<str>, _cx: &mut App) {}
    /// Zone and clock for the times shown.
    fn config(&self, cx: &App) -> SendLaterConfig;
}

/// One row, ready to draw.
#[derive(Clone, Debug, PartialEq)]
pub struct AggregateEntry {
    pub workspace: WorkspaceTag,
    pub target: AggregateTarget,
    pub title: String,
    /// The conversation's kind (`None` for a scheduled item).
    pub kind: Option<ConversationKind>,
    /// A muted conversation: its badge is grey.
    pub muted: bool,
    pub unread: bool,
    pub mentions: u32,
    /// Unread messages held for the row ("All unreads" only, shown rows only).
    pub count: Option<domain::HeldUnread>,
    /// Held mention texts, or the time of a scheduled item.
    pub lines: Vec<String>,
    pub tag: Option<String>,
    pub failed: bool,
    /// Unread message previews ("All unreads" only, shown rows only).
    pub previews: Vec<PreviewLine>,
    /// Newest message and read marker of the row's conversation.
    pub latest: Option<domain::MessageTs>,
    pub last_read: Option<domain::MessageTs>,
    /// A feed item's display strings (the All tab only).
    pub activity: Option<ActivityCard>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum AggregateEvent {
    /// Show this row in its workspace.
    Open {
        workspace: WorkspaceKey,
        target: AggregateTarget,
    },
    /// An Activity tab of another kind was chosen: show that view instead.
    Switch(AggregateKind),
    /// The Threads (`threads`) or Later tab was chosen: show the active
    /// workspace's view of it.
    OpenCollection {
        threads: bool,
    },
    Close,
}

/// The tabs of the Activity view.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ActivityTab {
    Unreads,
    Threads,
    Mentions,
    Later,
    /// The provider's activity feed. Declared last so the other tabs keep
    /// their numbers (selectors); drawn first.
    All,
}

impl ActivityTab {
    const ALL: [ActivityTab; 5] = [
        ActivityTab::All,
        ActivityTab::Unreads,
        ActivityTab::Threads,
        ActivityTab::Mentions,
        ActivityTab::Later,
    ];

    fn label(self, l: &i18n::Localizer) -> String {
        match self {
            ActivityTab::Unreads => t!(l, "aggregate-tab-unreads").into_owned(),
            ActivityTab::Threads => t!(l, "aggregate-tab-threads").into_owned(),
            ActivityTab::Mentions => t!(l, "aggregate-tab-mentions").into_owned(),
            ActivityTab::Later => t!(l, "aggregate-tab-later").into_owned(),
            ActivityTab::All => t!(l, "aggregate-tab-all").into_owned(),
        }
    }
}

/// Previews drawn per group before its "Show N more messages".
pub const PREVIEW_FOLD: usize = 3;

/// Byte ranges of the `@name` tokens of `text` (an `@` at the start of a
/// word, up to the next space, without trailing punctuation), drawn as
/// mention chips.
pub fn mention_spans(text: &str) -> Vec<Range<usize>> {
    let mut out = Vec::new();
    let mut prev: Option<char> = None;
    let mut iter = text.char_indices().peekable();
    while let Some((i, c)) = iter.next() {
        if c == '@' && prev.is_none_or(char::is_whitespace) {
            let mut end = i + 1;
            while let Some(&(j, d)) = iter.peek() {
                if d.is_whitespace() {
                    break;
                }
                end = j + d.len_utf8();
                iter.next();
            }
            let token = text[i + 1..end].trim_end_matches(|d: char| d.is_ascii_punctuation());
            if !token.is_empty() {
                out.push(i..i + 1 + token.len());
            }
            prev = text[..end].chars().next_back();
        } else {
            prev = Some(c);
        }
    }
    out
}

/// A group's fold and expand key: its workspace and conversation.
type GroupKey = (WorkspaceKey, ConversationId);

fn group_key(e: &AggregateEntry) -> Option<GroupKey> {
    match &e.target {
        AggregateTarget::Conversation(c) => Some((e.workspace.key.clone(), c.clone())),
        AggregateTarget::Message(id) | AggregateTarget::Thread(id) => {
            Some((e.workspace.key.clone(), id.conversation.clone()))
        }
        AggregateTarget::Schedule(_) => None,
    }
}

/// Rows drawn at first and added by each "Show more": a large account has
/// hundreds of unread conversations and laying them all out every frame is slow.
pub const PAGE: usize = 100;

type PreviewKey = (
    WorkspaceKey,
    ConversationId,
    Option<domain::MessageTs>,
    Option<domain::MessageTs>,
);

pub struct AggregateView<S: AggregateSource + 'static> {
    kind: AggregateKind,
    shown: usize,
    /// The rows as last read from the source; the view redraws only when they change.
    rows: Vec<AggregateEntry>,
    session: Entity<S>,
    /// Previews of the shown rows, keyed by row and by the newest message and
    /// read marker they were read at; only shown rows are kept.
    previews: HashMap<PreviewKey, Vec<PreviewLine>>,
    confirming: bool,
    /// Unread and mention counts shown on the Activity tabs (unfiltered).
    /// The third is the unread feed rows; `None` without an activity feed.
    counts: (usize, usize, Option<usize>),
    /// The workspaces the rows come from, before filtering, for the menu.
    workspaces: Vec<WorkspaceTag>,
    /// "Mentions only" (Unreads tab).
    mentions_only: bool,
    /// Only this workspace's rows; `None`: all workspaces.
    workspace_filter: Option<WorkspaceKey>,
    ws_menu_open: bool,
    /// The menu closed on this press, so the chip's click must not reopen it.
    ws_menu_just_closed: crate::menu_toggle::JustClosed,
    /// Folded groups, and groups showing all their previews.
    collapsed: HashSet<GroupKey>,
    expanded: HashSet<GroupKey>,
    /// The Later aside's groups (All unreads only), done items included.
    later: Vec<LaterGroup>,
    /// The aside's Done chip is on (else In progress).
    later_done: bool,
    /// The sidebar's width on screen now (0 when closed), which the Later
    /// aside's room depends on; the host sets it.
    sidebar_width: Pixels,
    focus: FocusHandle,
    _observe: Subscription,
}

impl<S: AggregateSource + 'static> EventEmitter<AggregateEvent> for AggregateView<S> {}

impl<S: AggregateSource + 'static> AggregateView<S> {
    pub fn new(kind: AggregateKind, session: Entity<S>, cx: &mut Context<Self>) -> Self {
        let observe = cx.observe(&session, |this, _, cx| this.refresh(cx));
        let rows = Vec::new();
        let mut this = Self {
            kind,
            session,
            shown: PAGE,
            rows,
            previews: HashMap::new(),
            confirming: false,
            counts: (0, 0, None),
            workspaces: Vec::new(),
            mentions_only: false,
            workspace_filter: None,
            ws_menu_open: false,
            ws_menu_just_closed: Default::default(),
            collapsed: HashSet::new(),
            expanded: HashSet::new(),
            later: Vec::new(),
            later_done: false,
            sidebar_width: themes::metrics::layout_sidebar(),
            focus: cx.focus_handle(),
            _observe: observe,
        };
        if kind == AggregateKind::Unreads {
            this.session.update(cx, |s, cx| s.load_later(cx));
        }
        if kind == AggregateKind::Activity {
            this.session.update(cx, |s, cx| s.load_activity(cx));
        }
        let (mut rows, tags, counts) = this.read(cx);
        this.fill_previews(&mut rows, cx);
        this.rows = rows;
        this.workspaces = tags;
        this.counts = counts;
        this.later = this.read_later(cx);
        this
    }

    /// The sidebar's width on screen now; redraws when it changes.
    pub fn set_sidebar_width(&mut self, width: Pixels, cx: &mut Context<Self>) {
        if self.sidebar_width != width {
            self.sidebar_width = width;
            cx.notify();
        }
    }

    /// The rows as filtered, the workspaces before filtering and the tab counts.
    fn read(&self, cx: &App) -> ViewRead {
        let all = self.all_entries(cx);
        let mut tags: Vec<WorkspaceTag> = Vec::new();
        for e in &all {
            if !tags.iter().any(|t| t.key == e.workspace.key) {
                tags.push(e.workspace.clone());
            }
        }
        let s = self.session.read(cx);
        let feed = s.has_activity(cx);
        let feed_unread =
            |all: &[AggregateEntry]| feed.then(|| all.iter().filter(|e| e.unread).count());
        let counts = match self.kind {
            AggregateKind::Unreads => (
                all.len(),
                all.iter().filter(|e| e.mentions > 0).count(),
                // The extra read: the All tab's count.
                feed.then(|| s.activity_unread(cx)),
            ),
            // The one extra read: the Unreads tab's count.
            AggregateKind::Mentions => (
                s.unreads(cx).len(),
                all.len(),
                feed.then(|| s.activity_unread(cx)),
            ),
            AggregateKind::Activity => {
                (s.unreads(cx).len(), s.mentions(cx).len(), feed_unread(&all))
            }
            AggregateKind::Scheduled => (0, 0, None),
        };
        let rows = all.into_iter().filter(|e| self.keeps(e)).collect();
        (rows, tags, counts)
    }

    /// Whether the filters keep row `e`.
    fn keeps(&self, e: &AggregateEntry) -> bool {
        self.workspace_filter
            .as_ref()
            .is_none_or(|k| *k == e.workspace.key)
            && (!self.mentions_only || self.kind != AggregateKind::Unreads || e.mentions > 0)
    }

    /// A filter is narrowing the rows.
    fn filtered(&self) -> bool {
        self.workspace_filter.is_some()
            || (self.mentions_only && self.kind == AggregateKind::Unreads)
    }

    /// Reads the rows again after a filter changed, and redraws.
    fn reload(&mut self, cx: &mut Context<Self>) {
        let (mut rows, tags, counts) = self.read(cx);
        self.fill_previews(&mut rows, cx);
        self.rows = rows;
        self.workspaces = tags;
        self.counts = counts;
        self.prune_groups();
        cx.notify();
    }

    /// Forgets fold state of groups no longer listed (bounded by the rows).
    fn prune_groups(&mut self) {
        let keys: HashSet<GroupKey> = self.rows.iter().filter_map(group_key).collect();
        self.collapsed.retain(|k| keys.contains(k));
        self.expanded.retain(|k| keys.contains(k));
    }

    /// "Mentions only" on the Unreads tab.
    pub fn set_mentions_only(&mut self, on: bool, cx: &mut Context<Self>) {
        if self.mentions_only != on {
            self.mentions_only = on;
            self.reload(cx);
        }
    }

    pub fn mentions_only(&self) -> bool {
        self.mentions_only
    }

    /// Shows only `workspace`'s rows (`None`: all workspaces) and closes the menu.
    pub fn set_workspace_filter(
        &mut self,
        workspace: Option<WorkspaceKey>,
        cx: &mut Context<Self>,
    ) {
        self.ws_menu_open = false;
        if self.workspace_filter != workspace {
            self.workspace_filter = workspace;
            self.reload(cx);
        } else {
            cx.notify();
        }
    }

    pub fn workspace_filter(&self) -> Option<&WorkspaceKey> {
        self.workspace_filter.as_ref()
    }

    /// The Unreads and Mentions counts of the tabs.
    pub fn tab_counts(&self) -> (usize, usize) {
        (self.counts.0, self.counts.1)
    }

    /// The unread feed rows (the All tab's count); `None` when no workspace
    /// has an activity feed, which hides the tab.
    pub fn activity_count(&self) -> Option<usize> {
        self.counts.2
    }

    /// Chooses an Activity tab: another kind asks the host to switch.
    pub fn select_tab(&mut self, tab: ActivityTab, cx: &mut Context<Self>) {
        let ev = match tab {
            ActivityTab::Unreads if self.kind != AggregateKind::Unreads => {
                AggregateEvent::Switch(AggregateKind::Unreads)
            }
            ActivityTab::Mentions if self.kind != AggregateKind::Mentions => {
                AggregateEvent::Switch(AggregateKind::Mentions)
            }
            ActivityTab::All if self.kind != AggregateKind::Activity => {
                AggregateEvent::Switch(AggregateKind::Activity)
            }
            ActivityTab::Threads => AggregateEvent::OpenCollection { threads: true },
            ActivityTab::Later => AggregateEvent::OpenCollection { threads: false },
            _ => return,
        };
        cx.emit(ev);
    }

    /// Folds or unfolds row `index`'s group.
    pub fn toggle_fold(&mut self, index: usize, cx: &mut Context<Self>) {
        if let Some(k) = self.rows.get(index).and_then(group_key) {
            if !self.collapsed.remove(&k) {
                self.collapsed.insert(k);
            }
            cx.notify();
        }
    }

    pub fn is_collapsed(&self, index: usize) -> bool {
        self.rows
            .get(index)
            .and_then(group_key)
            .is_some_and(|k| self.collapsed.contains(&k))
    }

    /// "Show N more messages": draws every held preview of row `index`.
    pub fn expand_group(&mut self, index: usize, cx: &mut Context<Self>) {
        if let Some(k) = self.rows.get(index).and_then(group_key) {
            self.expanded.insert(k);
            cx.notify();
        }
    }

    /// The rows as drawn, previews included.
    pub fn rows(&self) -> &[AggregateEntry] {
        &self.rows
    }

    /// Puts the previews on the shown unread rows: kept ones when the row's
    /// newest message and read marker are unchanged, else read from the source.
    fn fill_previews(&mut self, rows: &mut [AggregateEntry], cx: &App) {
        if self.kind != AggregateKind::Unreads {
            return;
        }
        let s = self.session.read(cx);
        let mut kept = HashMap::new();
        for e in rows.iter_mut().take(self.shown) {
            let AggregateTarget::Conversation(c) = &e.target else {
                continue;
            };
            let key = (
                e.workspace.key.clone(),
                c.clone(),
                e.latest.clone(),
                e.last_read.clone(),
            );
            let lines = match self.previews.remove(&key) {
                Some(read) => read,
                None => s.previews(&e.workspace.key, c, cx),
            };
            e.previews = lines.clone();
            // Never kept: the held messages change under the same key.
            e.count = s.unread_count(&e.workspace.key, c, cx);
            kept.insert(key, lines);
        }
        self.previews = kept;
    }

    /// Reads the rows again; redraws only when they differ.
    fn refresh(&mut self, cx: &mut Context<Self>) {
        let (mut rows, tags, counts) = self.read(cx);
        self.fill_previews(&mut rows, cx);
        let later = self.read_later(cx);
        if later != self.later {
            self.later = later;
            cx.notify();
        }
        if rows != self.rows || tags != self.workspaces || counts != self.counts {
            self.rows = rows;
            self.workspaces = tags;
            self.counts = counts;
            self.prune_groups();
            cx.notify();
        }
    }

    pub fn kind(&self) -> AggregateKind {
        self.kind
    }

    /// How many rows are drawn.
    pub fn shown(&self) -> usize {
        self.shown
    }

    /// Draws one more page of rows.
    pub fn show_more(&mut self, cx: &mut Context<Self>) {
        self.shown += PAGE;
        let mut rows = std::mem::take(&mut self.rows);
        self.fill_previews(&mut rows, cx);
        self.rows = rows;
        cx.notify();
    }

    /// The rows the filters keep, in the order the source gives them (the
    /// aggregates sort them).
    pub fn entries(&self, cx: &App) -> Vec<AggregateEntry> {
        let mut rows = self.all_entries(cx);
        rows.retain(|e| self.keeps(e));
        rows
    }

    /// Every row, before the filters.
    fn all_entries(&self, cx: &App) -> Vec<AggregateEntry> {
        let s = self.session.read(cx);
        let l = cx.localizer();
        match self.kind {
            AggregateKind::Unreads => s
                .unreads(cx)
                .into_iter()
                .map(|r| AggregateEntry {
                    target: AggregateTarget::Conversation(r.conversation),
                    workspace: r.workspace,
                    title: r.label.to_string(),
                    kind: Some(r.kind),
                    muted: r.muted,
                    unread: r.unread,
                    mentions: r.mentions,
                    lines: Vec::new(),
                    tag: None,
                    failed: false,
                    previews: Vec::new(),
                    count: None,
                    latest: r.latest,
                    last_read: r.last_read,
                    activity: None,
                })
                .collect(),
            AggregateKind::Mentions => s
                .mentions(cx)
                .into_iter()
                .map(|m| {
                    let held = m.messages.first().map(|f| f.id.clone());
                    let lines: Vec<String> = m
                        .messages
                        .iter()
                        .map(|x| format!("{}: {}", x.author, x.text))
                        .collect();
                    let load = lines.is_empty();
                    AggregateEntry {
                        target: match held {
                            Some(id) => AggregateTarget::Message(id),
                            None => AggregateTarget::Conversation(m.row.conversation),
                        },
                        workspace: m.row.workspace,
                        title: m.row.label.to_string(),
                        kind: Some(m.row.kind),
                        muted: m.row.muted,
                        unread: m.row.unread,
                        mentions: m.row.mentions,
                        lines,
                        tag: load.then(|| t!(l, "aggregate-open-to-load").into_owned()),
                        failed: false,
                        previews: Vec::new(),
                        count: None,
                        latest: m.row.latest,
                        last_read: m.row.last_read,
                        activity: None,
                    }
                })
                .collect(),
            AggregateKind::Scheduled => {
                let cfg = s.config(cx);
                let hc = crate::message_row::hour_cycle(cfg.clock);
                let mut items = s.scheduled(cx);
                items.sort_by_key(|i| i.post_at);
                items
                    .into_iter()
                    .map(|i| {
                        let when = jiff::Timestamp::from_second(i.post_at)
                            .map(|t| {
                                format!("{} {}", l.date(t, &cfg.zone), l.time(t, &cfg.zone, hc))
                            })
                            .unwrap_or_default();
                        let (tag, failed) = match &i.state {
                            None => (None, false),
                            Some(LocalScheduleState::Pending) => {
                                (Some(t!(l, "scheduled-local-tag").into_owned()), false)
                            }
                            Some(LocalScheduleState::Sending) => {
                                (Some(t!(l, "scheduled-sending").into_owned()), false)
                            }
                            Some(LocalScheduleState::Failed(why)) => (
                                Some(t!(l, "scheduled-failed", reason = why.as_str()).into_owned()),
                                true,
                            ),
                        };
                        AggregateEntry {
                            workspace: i.workspace,
                            target: AggregateTarget::Schedule(i.id),
                            title: t!(l, "scheduled-to", conversation = i.conversation.as_str())
                                .into_owned(),
                            kind: None,
                            muted: false,
                            unread: false,
                            mentions: 0,
                            lines: vec![i.text.to_string(), when],
                            tag,
                            failed,
                            previews: Vec::new(),
                            count: None,
                            latest: None,
                            last_read: None,
                            activity: None,
                        }
                    })
                    .collect()
            }
            AggregateKind::Activity => {
                let cfg = s.config(cx);
                let mut rows = s.activity(cx);
                // Newest first across workspaces (stable: a feed keeps its order).
                rows.sort_by_key(|r| std::cmp::Reverse(r.at));
                rows.into_iter()
                    .map(|r| {
                        let card = activity_card(&r, l, &cfg);
                        AggregateEntry {
                            workspace: r.workspace,
                            target: r.target,
                            title: card.heading.to_string(),
                            kind: None,
                            muted: false,
                            unread: r.unread,
                            mentions: 0,
                            lines: Vec::new(),
                            tag: None,
                            failed: false,
                            previews: Vec::new(),
                            count: None,
                            latest: None,
                            last_read: None,
                            activity: Some(card),
                        }
                    })
                    .collect()
            }
        }
    }

    /// Asks the host to show row `index` in its workspace.
    pub fn open(&mut self, index: usize, cx: &mut Context<Self>) {
        if let Some(e) = self.rows.get(index).cloned() {
            match &e.activity {
                Some(a) => {
                    self.open_activity(e.workspace.key, e.target, a.key.clone(), e.unread, cx)
                }
                None => self.open_target(e.workspace.key, e.target, cx),
            }
        }
    }

    /// Opens a feed row; an unread one is marked read in its workspace too.
    fn open_activity(
        &mut self,
        workspace: WorkspaceKey,
        target: AggregateTarget,
        key: Arc<str>,
        unread: bool,
        cx: &mut Context<Self>,
    ) {
        if unread {
            self.session
                .update(cx, |s, cx| s.mark_activity_read(&workspace, &key, cx));
        }
        cx.emit(AggregateEvent::Open { workspace, target });
    }

    /// Opens a row by what it points at, so a refresh between paint and
    /// click cannot open a different row.
    fn open_target(
        &mut self,
        workspace: WorkspaceKey,
        target: AggregateTarget,
        cx: &mut Context<Self>,
    ) {
        cx.emit(AggregateEvent::Open { workspace, target });
    }

    /// "Mark read" on a row: marks its conversation read at `latest`, the
    /// newest message the row showed (what the user saw, not what came since).
    pub fn mark_read(
        &mut self,
        workspace: WorkspaceKey,
        conversation: ConversationId,
        latest: domain::MessageTs,
        cx: &mut Context<Self>,
    ) {
        self.session.update(cx, |s, cx| {
            s.mark_read(&workspace, &conversation, latest, cx)
        });
    }

    pub fn confirming(&self) -> bool {
        self.confirming
    }

    /// "Mark all read": asks first.
    pub fn request_mark_all_read(&mut self, cx: &mut Context<Self>) {
        if self.kind == AggregateKind::Unreads && !self.rows.is_empty() {
            self.confirming = true;
            cx.notify();
        }
    }

    pub fn confirm_mark_all_read(&mut self, cx: &mut Context<Self>) {
        if !self.confirming {
            return;
        }
        self.confirming = false;
        if self.filtered() {
            // Only the rows the filters keep, each at the newest message it showed.
            let rows: Vec<(WorkspaceKey, ConversationId, domain::MessageTs)> = self
                .rows
                .iter()
                .filter_map(|e| match (&e.target, &e.latest) {
                    (AggregateTarget::Conversation(c), Some(t)) => {
                        Some((e.workspace.key.clone(), c.clone(), t.clone()))
                    }
                    _ => None,
                })
                .collect();
            self.session.update(cx, |s, cx| {
                for (ws, c, t) in rows {
                    s.mark_read(&ws, &c, t, cx);
                }
            });
        } else {
            self.session.update(cx, |s, cx| s.mark_all_read(cx));
        }
        cx.notify();
    }

    pub fn cancel_mark_all_read(&mut self, cx: &mut Context<Self>) {
        self.confirming = false;
        cx.notify();
    }

    fn on_key_down(&mut self, ev: &KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        if ev.keystroke.key == "escape" {
            if self.ws_menu_open {
                self.ws_menu_open = false;
                cx.notify();
            } else if self.confirming {
                self.cancel_mark_all_read(cx);
            } else {
                cx.emit(AggregateEvent::Close);
            }
        }
    }
}

impl<S: AggregateSource + 'static> Focusable for AggregateView<S> {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

/// A small text button.
pub(crate) fn button(
    id: impl Into<gpui::ElementId>,
    label: String,
    color: Hsla,
    on: impl Fn(&mut Window, &mut App) + 'static,
) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id)
        .cursor_pointer()
        .text_size(themes::metrics::text_xs())
        .text_color(color)
        .child(label)
        .on_click(move |_, w, cx| on(w, cx))
}

/// A header chip (board `.chip`, `.chip.on`): a pill with a leading icon.
fn chip(
    id: &'static str,
    on: bool,
    icon: Option<crate::icon::IconName>,
    label: SharedString,
    trailing: Option<crate::icon::IconName>,
    theme: &themes::Theme,
) -> gpui::Stateful<gpui::Div> {
    use themes::metrics as m;
    let colors = theme.colors();
    let tokens = parla_tokens(theme);
    let fg = if on {
        tokens.accent_soft_text
    } else {
        colors.text_muted
    };
    div()
        .id(id)
        .debug_selector(move || id.to_string())
        .flex()
        .flex_none()
        .items_center()
        .gap(m::SPACE_3)
        .py(m::SPACE_2)
        .px(m::SPACE_5)
        .rounded(m::radius_full())
        .border(themes::metrics::border_width_hairline())
        .border_color(if on {
            gpui::transparent_black()
        } else {
            colors.border
        })
        .bg(if on {
            colors.accent_soft
        } else {
            tokens.bg_sunken
        })
        .text_color(fg)
        .text_size(m::font_size_xs())
        .font_weight(m::font_weight_medium())
        .cursor_pointer()
        .tab_stop(true)
        .focusable()
        .focus_visible(crate::controls::focus_style(colors))
        .role(gpui::Role::Button)
        .children(icon.map(|i| crate::icon::Icon::new(i).size(m::ICON_SIZE_SM).color(fg)))
        .child(label)
        .children(trailing.map(|t| crate::icon::Icon::new(t).size(m::ICON_SIZE_SM).color(fg)))
}

impl<S: AggregateSource + 'static> AggregateView<S> {
    /// The Activity tab strip (board Activity): a signal underline on the
    /// open tab, a count pill on Unreads and Mentions.
    fn tabs(&self, theme: &themes::Theme, cx: &mut Context<Self>) -> gpui::Div {
        use themes::metrics as m;
        let colors = theme.colors();
        let tokens = parla_tokens(theme);
        let mut strip = div()
            .flex()
            .flex_none()
            .items_center()
            .gap(m::SPACE_7)
            .px(m::SPACE_7)
            .bg(colors.surface_background)
            .border_b(themes::metrics::border_width_hairline())
            .border_color(tokens.border_subtle)
            .text_size(m::font_size_sm());
        for tab in ActivityTab::ALL {
            // The All tab needs a provider with an activity feed.
            if tab == ActivityTab::All && self.counts.2.is_none() {
                continue;
            }
            let (active, count) = match tab {
                ActivityTab::All => (
                    self.kind == AggregateKind::Activity,
                    self.counts.2.unwrap_or(0),
                ),
                ActivityTab::Unreads => (self.kind == AggregateKind::Unreads, self.counts.0),
                ActivityTab::Mentions => (self.kind == AggregateKind::Mentions, self.counts.1),
                ActivityTab::Threads | ActivityTab::Later => (false, 0),
            };
            let el = div()
                .id(("aggregate-tab", tab as usize))
                .debug_selector(move || format!("aggregate-tab-{}", tab as usize))
                .flex()
                .items_center()
                .gap(m::SPACE_3)
                .h(m::SPACE_10)
                .px(m::SPACE_1)
                .cursor_pointer()
                .tab_stop(true)
                .focusable()
                .focus_visible(crate::controls::focus_style(colors))
                .role(gpui::Role::Tab)
                .aria_selected(active)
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
                    m::font_weight_semibold()
                } else {
                    m::font_weight_medium()
                })
                .child(tab.label(cx.localizer()))
                .when(count > 0, |d| {
                    d.child(
                        div()
                            .px(m::SPACE_3)
                            .rounded(m::radius_full())
                            .text_size(m::font_size_2xs())
                            .font_weight(m::font_weight_bold())
                            .bg(if active {
                                tokens.signal_soft
                            } else {
                                tokens.bg_sunken
                            })
                            .text_color(if active {
                                tokens.signal_text
                            } else {
                                colors.text_muted
                            })
                            .child(count.to_string()),
                    )
                });
            strip = strip.child(crate::controls::on_activate(el, cx, move |this, _, cx| {
                this.select_tab(tab, cx)
            }));
        }
        strip
    }

    /// The scope chip and its menu: "All workspaces" and each workspace listed.
    fn workspace_chip(&self, theme: &themes::Theme, cx: &mut Context<Self>) -> gpui::Div {
        use themes::metrics as m;
        let colors = theme.colors();
        let label: SharedString = match &self.workspace_filter {
            Some(k) => self
                .workspaces
                .iter()
                .find(|t| t.key == *k)
                .map(|t| t.name.clone())
                .unwrap_or_else(|| t!(cx, "aggregate-all-workspaces").into_owned().into()),
            None => t!(cx, "aggregate-all-workspaces").into_owned().into(),
        };
        let open = self.ws_menu_open;
        let c = chip(
            "aggregate-chip-workspaces",
            true,
            Some(crate::icon::IconName::Layers),
            label,
            Some(crate::icon::IconName::ChevDown),
            theme,
        )
        .aria_expanded(open);
        let c = crate::controls::on_activate(c, cx, |this, _, cx| {
            if !this.ws_menu_just_closed.take(&()) {
                this.ws_menu_open = !this.ws_menu_open;
                cx.notify();
            }
        });
        let menu = open.then(|| {
            let hover = colors.element_hover;
            let mut menu = div()
                .id("aggregate-ws-menu")
                .debug_selector(|| "aggregate-ws-menu".into())
                .role(gpui::Role::Menu)
                .mt(m::SPACE_2)
                .p(m::SPACE_2)
                .min_w(m::LAYOUT_FIELD_MD)
                .flex()
                .flex_col()
                .rounded(m::radius_md())
                .border(themes::metrics::border_width_hairline())
                .border_color(colors.border)
                .bg(colors.elevated_surface_background)
                .shadow(crate::controls::shadow(crate::controls::Shadow::Md))
                .text_size(m::font_size_sm())
                .text_color(colors.text)
                .on_mouse_down_out(cx.listener(|this, _, _, cx| {
                    // Kept until the chip's click: the root clears it at the
                    // start of every press (`render`).
                    if this.ws_menu_open {
                        this.ws_menu_open = false;
                        this.ws_menu_just_closed.closed(());
                        cx.notify();
                    }
                }));
            let mut items: Vec<(Option<WorkspaceKey>, SharedString)> =
                vec![(None, t!(cx, "aggregate-all-workspaces").into_owned().into())];
            items.extend(
                self.workspaces
                    .iter()
                    .map(|t| (Some(t.key.clone()), t.name.clone())),
            );
            for (n, (key, name)) in items.into_iter().enumerate() {
                let chosen = key == self.workspace_filter;
                let item = div()
                    .id(("aggregate-ws-item", n))
                    .debug_selector(move || format!("aggregate-ws-item-{n}"))
                    .role(gpui::Role::MenuItem)
                    .aria_label(name.clone())
                    .h(m::text_rows(m::LAYOUT_MENU_ROW, &[m::font_size_sm()]))
                    .px(m::SPACE_5)
                    .flex()
                    .items_center()
                    .rounded(m::radius_sm())
                    .cursor_pointer()
                    .tab_stop(true)
                    .focusable()
                    .focus_visible(crate::controls::focus_style(colors))
                    .hover(move |d| d.bg(hover))
                    .when(chosen, |d| d.font_weight(m::font_weight_semibold()))
                    .child(name);
                menu = menu.child(crate::controls::on_activate(
                    item,
                    cx,
                    move |this, _, cx| this.set_workspace_filter(key.clone(), cx),
                ));
            }
            gpui::deferred(
                gpui::anchored()
                    .snap_to_window_with_margin(m::SPACE_2)
                    .child(menu),
            )
            .beyond_window()
        });
        div()
            .relative()
            .flex_none()
            .child(c)
            .when_some(menu, |d, p| {
                d.child(div().absolute().left_0().top(m::SPACE_8).child(p))
            })
    }
}

impl<S: AggregateSource + 'static> Render for AggregateView<S> {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        use themes::metrics as m;
        let theme = cx.theme().clone();
        let colors = theme.colors();
        // Read once, outside the row loop: a long list reads nothing per row.
        let tokens = parla_tokens(&theme);
        let error = theme.status().error;
        let count = self.rows.len();
        let entries: Vec<(AggregateEntry, bool, bool)> = self
            .rows
            .iter()
            .take(self.shown)
            .map(|e| {
                let key = group_key(e);
                let folded = key.as_ref().is_some_and(|k| self.collapsed.contains(k));
                let all = key.as_ref().is_some_and(|k| self.expanded.contains(k));
                (e.clone(), folded, all)
            })
            .collect();
        let this = cx.entity();
        let activity = self.kind != AggregateKind::Scheduled;
        let empty = match self.kind {
            AggregateKind::Unreads => t!(cx, "aggregate-unreads-empty").into_owned(),
            AggregateKind::Mentions => t!(cx, "aggregate-mentions-empty").into_owned(),
            AggregateKind::Scheduled => t!(cx, "scheduled-empty").into_owned(),
            AggregateKind::Activity => t!(cx, "aggregate-activity-empty").into_owned(),
        };
        let title = if activity {
            t!(cx, "aggregate-activity-title").into_owned()
        } else {
            t!(cx, "aggregate-scheduled-title").into_owned()
        };
        let mut body = div()
            .id("aggregate-list")
            .flex()
            .flex_col()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .overflow_y_scroll()
            .pb(m::SPACE_5)
            .bg(colors.background);
        if count == 0 {
            let empty = list_note(empty, colors).debug_selector(|| "aggregate-empty".into());
            body = body.child(crate::motion::hello("aggregate-hello", empty, cx));
        }
        let more = count.saturating_sub(self.shown);
        let hover = colors.element_hover;
        let unreads = self.kind == AggregateKind::Unreads;
        let mark_label: SharedString = t!(cx, "aggregate-mark-read").into_owned().into();
        let open_label: SharedString = t!(cx, "aggregate-open-channel").into_owned().into();
        let (fold_label, unfold_label): (SharedString, SharedString) = (
            t!(cx, "aggregate-fold").into_owned().into(),
            t!(cx, "aggregate-unfold").into_owned().into(),
        );
        let chip_style = HighlightStyle {
            color: Some(tokens.mention_text),
            font_weight: Some(m::font_weight_semibold()),
            ..Default::default()
        };
        // The previews' text column starts past the card padding, avatar and gap.
        let text_column = m::SPACE_6 + m::LAYOUT_AVATAR_MD + m::SPACE_5;
        for (i, (e, folded, all)) in entries.into_iter().enumerate() {
            if let Some(card) = e.activity.clone() {
                body = body.child(self.activity_row(i, &e, card, &theme, cx));
                continue;
            }
            let v = this.clone();
            let (open_ws, open_target) = (e.workspace.key.clone(), e.target.clone());
            let accent = e.workspace.accent.unwrap_or(colors.text_accent);
            let emphasised = e.unread || e.mentions > 0;
            let has_body = !e.lines.is_empty() || e.tag.is_some() || !e.previews.is_empty();
            let painted = match (&e.target, &e.latest) {
                (AggregateTarget::Conversation(c), Some(t)) if unreads => {
                    Some((e.workspace.key.clone(), c.clone(), t.clone()))
                }
                _ => None,
            };
            let mark = painted.map(|(ws, c, latest)| {
                let button = crate::controls::no_focus_on_click(
                    crate::controls::button_small(
                        ("aggregate-mark-read", i),
                        mark_label.clone(),
                        crate::controls::ButtonKind::Secondary,
                        colors,
                    )
                    .flex_none()
                    // Icon first, as on the board: the label is added first.
                    .flex_row_reverse()
                    .gap(m::SPACE_2)
                    .debug_selector(move || format!("aggregate-mark-read-{i}")),
                )
                .child(
                    crate::icon::Icon::new(crate::icon::IconName::Check)
                        .size(m::ICON_SIZE_SM)
                        .color(colors.text_muted),
                );
                // The row opens on a click; the button must not.
                crate::controls::on_activate(button, cx, move |v, _, cx| {
                    cx.stop_propagation();
                    v.mark_read(ws.clone(), c.clone(), latest.clone(), cx);
                })
            });
            let channel = matches!(
                e.kind,
                Some(ConversationKind::Channel | ConversationKind::PrivateChannel)
            );
            // "Open channel" (ghost) before Mark read on a channel group. A tight
            // row keeps the action as an arrow.
            let open_channel = match &e.target {
                AggregateTarget::Conversation(c) if unreads && channel => {
                    let open = {
                        let (v, ws, c) = (this.clone(), e.workspace.key.clone(), c.clone());
                        move |cx: &mut App| {
                            cx.stop_propagation();
                            v.update(cx, |v, cx| {
                                v.open_target(
                                    ws.clone(),
                                    AggregateTarget::Conversation(c.clone()),
                                    cx,
                                )
                            });
                        }
                    };
                    let button = crate::controls::no_focus_on_click(
                        crate::controls::button_small(
                            ("aggregate-open-channel", i),
                            open_label.clone(),
                            crate::controls::ButtonKind::Secondary,
                            colors,
                        )
                        .flex_none()
                        .bg(gpui::transparent_black())
                        .border_color(gpui::transparent_black())
                        .text_color(colors.text_muted)
                        .hover(move |d| d.bg(hover))
                        .debug_selector(move || format!("aggregate-open-channel-{i}")),
                    );
                    let words = {
                        let (ws, c) = (e.workspace.key.clone(), c.clone());
                        crate::controls::on_activate(button, cx, move |v, _, cx| {
                            cx.stop_propagation();
                            v.open_target(ws.clone(), AggregateTarget::Conversation(c.clone()), cx);
                        })
                    };
                    let (label, colors) = (open_label.clone(), *colors);
                    Some(GiveWay::new(
                        words,
                        m::LAYOUT_ICON_BUTTON_SM,
                        move |_, _| {
                            let open = open.clone();
                            crate::controls::icon_button_styled(
                                ("aggregate-open-channel", i),
                                crate::icon::IconName::ArrowRight,
                                label.clone(),
                                crate::controls::IconButtonSize::Small,
                                Some(colors.text_muted),
                                false,
                                &colors,
                                move |_, cx| open(cx),
                            )
                            .debug_selector(move || format!("aggregate-open-channel-{i}"))
                            .role(gpui::Role::Button)
                            .aria_label(label.clone())
                            .into_any_element()
                        },
                    ))
                }
                _ => None,
            };
            // The fold chevron of a group with a body.
            let fold = has_body.then(|| {
                let label = if folded {
                    unfold_label.clone()
                } else {
                    fold_label.clone()
                };
                let v = this.clone();
                crate::controls::icon_button_styled(
                    ("aggregate-fold", i),
                    if folded {
                        crate::icon::IconName::ChevRight
                    } else {
                        crate::icon::IconName::ChevDown
                    },
                    label.clone(),
                    crate::controls::IconButtonSize::Small,
                    Some(tokens.text_subtle),
                    false,
                    colors,
                    move |_, cx| {
                        cx.stop_propagation();
                        v.update(cx, |v, cx| v.toggle_fold(i, cx));
                    },
                )
                .debug_selector(move || format!("aggregate-fold-{i}"))
                .role(gpui::Role::Button)
                .aria_label(label)
                .aria_expanded(!folded)
            });
            // Channel: hash; direct message: the person's avatar; group: people.
            let lead = match e.kind {
                Some(ConversationKind::Direct) => {
                    div()
                        .flex()
                        .flex_none()
                        .child(crate::message_row::avatar_sized(
                            &e.title,
                            &theme,
                            m::LAYOUT_AVATAR_2XS,
                            None,
                        ))
                }
                Some(ConversationKind::Group) => div().flex().flex_none().child(
                    crate::icon::Icon::new(crate::icon::IconName::Users)
                        .size(m::ICON_SIZE_MD)
                        .color(colors.text_muted),
                ),
                Some(_) => div().flex().flex_none().child(
                    crate::icon::Icon::new(crate::icon::IconName::Hash)
                        .size(m::ICON_SIZE_MD)
                        .color(colors.text_muted),
                ),
                // A scheduled item keeps its workspace's accent dot.
                None => div()
                    .flex_none()
                    .size(m::SPACE_4)
                    .rounded(m::radius_full())
                    .bg(accent),
            };
            let name = if e.kind.is_some() {
                e.title.trim_start_matches('#').to_string()
            } else {
                e.title.clone()
            };
            // A muted conversation's badge is grey (board `--bg-sunken`).
            let (badge_bg, badge_fg) = if e.muted {
                (tokens.bg_sunken, colors.text_muted)
            } else {
                (error, tokens.danger_text)
            };
            // "Collapsed · Lena, Tomás and 1 other": who wrote the folded previews.
            let summary = (folded && has_body).then(|| {
                let mut names: Vec<&str> = Vec::new();
                for p in &e.previews {
                    if !names.contains(&&*p.author) {
                        names.push(&*p.author);
                    }
                }
                if names.is_empty() {
                    t!(cx, "aggregate-collapsed-plain").into_owned()
                } else {
                    let others = names.len().saturating_sub(2);
                    let shown = names[..names.len().min(2)].join(", ");
                    t!(
                        cx,
                        "aggregate-collapsed",
                        names = shown.as_str(),
                        others = others
                    )
                    .into_owned()
                }
            });
            // The workspace gives way first; its full name stays in the tooltip
            // and the accessible name.
            let workspace_tag = {
                let (name, color) = (e.workspace.name.clone(), tokens.text_subtle);
                let tag = move |width: Option<Pixels>| {
                    div()
                        .id(("aggregate-tag", i))
                        .debug_selector(move || format!("aggregate-tag-{i}"))
                        .role(gpui::Role::Label)
                        .aria_label(name.clone())
                        .tooltip(crate::reactions::tooltip_shared(name.clone()))
                        .text_size(m::font_size_xs())
                        .text_color(color)
                        .map(|d| match width {
                            Some(w) => d.w(w).truncate(),
                            None => d.whitespace_nowrap(),
                        })
                        .child(name.clone())
                };
                GiveWay::new(tag(None), m::SPACE_0, move |w, _| {
                    tag(Some(w)).into_any_element()
                })
            };

            let mut row = div()
                .id(("aggregate-row", i))
                .debug_selector(move || format!("aggregate-row-{i}"))
                .flex()
                .flex_col()
                .mx(m::SPACE_7)
                .mt(m::SPACE_5)
                .rounded(m::radius_lg())
                .border(themes::metrics::border_width_hairline())
                .border_color(colors.border)
                .bg(colors.surface_background)
                .overflow_hidden()
                .cursor_pointer()
                .hover(move |d| d.bg(hover))
                .on_click(move |_, _, cx| {
                    let (ws, target) = (open_ws.clone(), open_target.clone());
                    v.update(cx, |v, cx| v.open_target(ws, target, cx))
                })
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(m::SPACE_4)
                        .min_h(m::LAYOUT_GROUP_HEADER)
                        .pl(m::SPACE_5)
                        .pr(m::SPACE_4)
                        .py(m::SPACE_2)
                        .when(has_body && !folded, |d| {
                            d.border_b(themes::metrics::border_width_hairline())
                                .border_color(tokens.border_subtle)
                        })
                        .children(fold)
                        .child(lead)
                        .child(
                            div()
                                .debug_selector(move || format!("aggregate-name-{i}"))
                                .min_w_0()
                                .truncate()
                                .text_size(m::font_size_md())
                                .font_weight(if emphasised {
                                    m::font_weight_bold()
                                } else {
                                    m::font_weight_medium()
                                })
                                .child(name),
                        )
                        // Nested so each gives way in turn: the workspace, the words
                        // of "Open channel", and only then the channel's name.
                        .child(
                            div()
                                .flex_1()
                                .flex()
                                .items_center()
                                .gap(m::SPACE_4)
                                .child(
                                    div()
                                        .flex_1()
                                        .flex()
                                        .items_center()
                                        .gap(m::SPACE_4)
                                        .child(workspace_tag)
                                        .when(e.mentions > 0, |d| {
                                            d.child(
                                                div()
                                                    .debug_selector(move || {
                                                        format!("aggregate-badge-{i}")
                                                    })
                                                    .flex_none()
                                                    .min_w(m::SPACE_8)
                                                    .px(m::SPACE_3)
                                                    .flex()
                                                    .justify_center()
                                                    .rounded(m::radius_full())
                                                    .bg(badge_bg)
                                                    .text_color(badge_fg)
                                                    .text_size(m::font_size_2xs())
                                                    .font_weight(m::font_weight_bold())
                                                    .child(e.mentions.to_string()),
                                            )
                                        })
                                        // Unread without a mention: the held count, in grey.
                                        .when_some(e.count.filter(|_| e.mentions == 0), |d, n| {
                                            d.child(
                                                div()
                                                    .debug_selector(move || {
                                                        format!("aggregate-count-{i}")
                                                    })
                                                    .flex_none()
                                                    .min_w(m::SPACE_8)
                                                    .px(m::SPACE_3)
                                                    .flex()
                                                    .justify_center()
                                                    .rounded(m::radius_full())
                                                    .bg(tokens.bg_sunken)
                                                    .text_color(colors.text_muted)
                                                    .text_size(m::font_size_2xs())
                                                    .font_weight(m::font_weight_bold())
                                                    .child(if n.partial {
                                                        format!("{}+", n.count)
                                                    } else {
                                                        n.count.to_string()
                                                    }),
                                            )
                                        })
                                        .when_some(summary, |d, s| {
                                            let s: SharedString = s.into();
                                            let color = tokens.text_subtle;
                                            let line = move |width: Option<Pixels>| {
                                                div()
                                                    .debug_selector(move || {
                                                        format!("aggregate-collapsed-{i}")
                                                    })
                                                    .text_size(m::font_size_xs())
                                                    .text_color(color)
                                                    .map(|d| match width {
                                                        Some(w) => d.w(w).truncate(),
                                                        None => d.whitespace_nowrap(),
                                                    })
                                                    .child(s.clone())
                                            };
                                            d.child(div().flex().ml(m::SPACE_3).child(
                                                GiveWay::new(
                                                    line(None),
                                                    m::SPACE_0,
                                                    move |w, _| line(Some(w)).into_any_element(),
                                                ),
                                            ))
                                        }),
                                )
                                .children(open_channel),
                        )
                        .children(mark),
                );
            if has_body && !folded {
                let mut block = div().flex().flex_col().py(m::SPACE_2);
                let held = e.previews.len();
                let drawn = if all { held } else { held.min(PREVIEW_FOLD) };
                for (n, p) in e.previews.into_iter().take(drawn).enumerate() {
                    let spans = mention_spans(&p.text);
                    block = block.child(
                        div()
                            // Each line's avatar needs its own accessibility
                            // id: the lines are often by one person (PAR-147).
                            .id(("aggregate-preview", n))
                            .debug_selector(move || format!("aggregate-preview-{i}-{n}"))
                            .flex()
                            .gap(m::SPACE_5)
                            .min_w_0()
                            .px(m::SPACE_6)
                            .py(m::SPACE_4)
                            .when(p.mention, |d| d.bg(tokens.message_mention_background))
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
                                    .child(
                                        div()
                                            .flex()
                                            .items_baseline()
                                            .gap(m::SPACE_4)
                                            .child(
                                                div()
                                                    .text_size(m::font_size_md())
                                                    .font_weight(m::font_weight_bold())
                                                    .child(p.author),
                                            )
                                            .child(
                                                div()
                                                    .text_size(m::font_size_xs())
                                                    .text_color(tokens.text_subtle)
                                                    .child(p.time),
                                            ),
                                    )
                                    .child(
                                        div()
                                            .text_size(m::font_size_md())
                                            .text_color(colors.text)
                                            .truncate()
                                            .child(StyledText::new(p.text).with_highlights(
                                                spans.into_iter().map(|r| (r, chip_style)),
                                            )),
                                    ),
                            ),
                    );
                }
                if drawn < held {
                    let left = held - drawn;
                    let link = div()
                        .id(("aggregate-group-more", i))
                        .debug_selector(move || format!("aggregate-group-more-{i}"))
                        .pl(text_column)
                        .pt(m::SPACE_2)
                        .pb(m::SPACE_4)
                        .cursor_pointer()
                        .tab_stop(true)
                        .focusable()
                        .focus_visible(crate::controls::focus_style(colors))
                        .role(gpui::Role::Button)
                        .text_size(m::font_size_sm())
                        .font_weight(m::font_weight_semibold())
                        .text_color(colors.text_accent)
                        .child(t!(cx, "aggregate-show-more-messages", count = left).into_owned());
                    block = block.child(crate::controls::on_activate(link, cx, move |v, _, cx| {
                        cx.stop_propagation();
                        v.expand_group(i, cx);
                    }));
                }
                if !e.lines.is_empty() || e.tag.is_some() {
                    let mut lines = div()
                        .flex()
                        .flex_col()
                        .gap(m::SPACE_1)
                        .px(m::SPACE_5)
                        .py(m::SPACE_2);
                    for (n, line) in e.lines.into_iter().enumerate() {
                        lines = lines.child(if n == 0 {
                            div()
                                .text_size(m::font_size_sm())
                                .text_color(colors.text)
                                .child(line)
                        } else {
                            div()
                                .text_size(m::font_size_xs())
                                .text_color(colors.text_muted)
                                .child(line)
                        });
                    }
                    if let Some(tag) = e.tag {
                        let color = if e.failed { error } else { colors.text_muted };
                        lines = lines.child(
                            div()
                                .text_size(m::font_size_xs())
                                .text_color(color)
                                .child(tag),
                        );
                    }
                    block = block.child(lines);
                }
                row = row.child(block);
            }
            body = body.child(row);
        }
        if more > 0 {
            let v = this.clone();
            body = body.child(
                div()
                    .debug_selector(|| "aggregate-show-more".into())
                    .px(m::SPACE_7)
                    .pt(m::SPACE_5)
                    .child(button(
                        "aggregate-show-more",
                        t!(cx, "aggregate-show-more", count = more).into_owned(),
                        colors.text_accent,
                        move |_, cx| v.update(cx, |v, cx| v.show_more(cx)),
                    )),
            );
        }
        let this_req = this.clone();
        let (t_yes, t_no) = (this.clone(), this);
        let mark =
            (self.kind == AggregateKind::Unreads && count > 0 && !self.confirming).then(|| {
                // Board `.btn.btn-sm` with a check icon. The board's ⇧Esc key
                // cap is left out: no key is bound to it.
                crate::controls::on_activate_app(
                    crate::controls::small_button_with_icon(
                        "aggregate-mark-all",
                        crate::icon::IconName::Check,
                        t!(cx, "aggregate-mark-all-read").into_owned(),
                        crate::controls::ButtonKind::Secondary,
                        colors,
                    )
                    .debug_selector(|| "aggregate-mark-all".into()),
                    move |_, cx| this_req.update(cx, |v, cx| v.request_mark_all_read(cx)),
                )
            });
        let confirm = self.confirming.then(|| {
            div()
                .debug_selector(|| "aggregate-confirm".into())
                .flex()
                .items_center()
                .gap(m::SPACE_5)
                .px(m::SPACE_7)
                .py(m::SPACE_4)
                .bg(colors.surface_background)
                .border_b(themes::metrics::border_width_hairline())
                .border_color(tokens.border_subtle)
                .text_size(m::font_size_sm())
                .child(t!(cx, "aggregate-confirm-mark", count = count).into_owned())
                .child(button(
                    "aggregate-confirm-yes",
                    t!(cx, "aggregate-confirm").into_owned(),
                    colors.text_accent,
                    move |_, cx| t_yes.update(cx, |v, cx| v.confirm_mark_all_read(cx)),
                ))
                .child(button(
                    "aggregate-confirm-no",
                    t!(cx, "scheduled-cancel").into_owned(),
                    colors.text_muted,
                    move |_, cx| t_no.update(cx, |v, cx| v.cancel_mark_all_read(cx)),
                ))
        });
        let ws_chip = activity.then(|| self.workspace_chip(&theme, cx));
        let mentions_chip = unreads.then(|| {
            let on = self.mentions_only;
            let c = chip(
                "aggregate-chip-mentions",
                on,
                Some(crate::icon::IconName::Filter),
                t!(cx, "aggregate-mentions-only").into_owned().into(),
                None,
                &theme,
            )
            .aria_selected(on);
            crate::controls::on_activate(c, cx, move |this, _, cx| this.set_mentions_only(!on, cx))
        });
        let tabs = activity.then(|| self.tabs(&theme, cx));
        // Beside the call pill a narrow row has no room for All unreads'
        // actions: they take a line of their own under it.
        let pill = crate::header_call_pill(window, cx);
        let pane = window.viewport_size().width - m::layout_rail() - self.sidebar_width;
        let below = unreads && pill.is_some() && crate::call_pill::header_is_narrow(pane);
        let actions = [
            mentions_chip.map(IntoElement::into_any_element),
            mark.map(IntoElement::into_any_element),
        ];
        let (actions, actions_below) = if below {
            let line = div()
                .debug_selector(|| "aggregate-actions".into())
                .flex()
                .flex_none()
                .flex_wrap()
                .items_center()
                .gap(m::SPACE_5)
                .px(m::SPACE_7)
                .py(m::SPACE_4)
                .bg(colors.surface_background)
                .border_b(themes::metrics::border_width_hairline())
                .border_color(tokens.border_subtle)
                .children(actions.into_iter().flatten());
            (None, Some(line))
        } else {
            (Some(actions.into_iter().flatten()), None)
        };
        // The Later aside beside All unreads, when the window has room for it.
        let aside = (unreads && later_aside_fits(window.viewport_size().width, self.sidebar_width))
            .then(|| self.later_aside(&theme, cx));
        div()
            .key_context(KEY_CONTEXT)
            .track_focus(&self.focus)
            .on_key_down(cx.listener(Self::on_key_down))
            // Runs before the workspace menu's press-outside (crate::menu_toggle).
            .capture_any_mouse_down(cx.listener(|this, _, _, _| {
                this.ws_menu_just_closed.clear();
            }))
            .flex()
            .flex_col()
            .size_full()
            .min_w_0()
            .bg(colors.background)
            .text_color(colors.text)
            .child(
                div()
                    .debug_selector(|| "aggregate-header".into())
                    .flex()
                    .flex_none()
                    .justify_between()
                    .items_center()
                    .gap(m::SPACE_5)
                    .min_w_0()
                    .min_h(m::LAYOUT_HEADER)
                    .py(m::SPACE_5)
                    .px(m::SPACE_7)
                    .bg(colors.surface_background)
                    // Activity's tab strip draws the rule under the header, and
                    // so does the line of actions.
                    .when(!activity && !below, |d| {
                        d.border_b(themes::metrics::border_width_hairline())
                            .border_color(tokens.border_subtle)
                    })
                    .when(activity, |d| {
                        d.child(
                            div().flex().flex_none().child(
                                crate::icon::Icon::new(crate::icon::IconName::Inbox)
                                    .size(m::ICON_SIZE_LG)
                                    .color(colors.text_muted),
                            ),
                        )
                    })
                    // Actions that do not fit beside the title wrap under it.
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .flex_1()
                            .min_w_0()
                            .items_center()
                            .gap(m::SPACE_5)
                            .child(
                                div()
                                    .debug_selector(|| "aggregate-title".into())
                                    .flex_1()
                                    .whitespace_nowrap()
                                    .text_size(m::font_size_xl())
                                    .font_weight(m::font_weight_bold())
                                    .child(title),
                            )
                            .children(ws_chip)
                            .children(actions.into_iter().flatten()),
                    )
                    .children(pill)
                    .child(crate::controls::icon_button(
                        "aggregate-close",
                        crate::icon::IconName::X,
                        t!(cx, "close-label").into_owned(),
                        colors,
                        {
                            let this = cx.entity();
                            move |_, cx| this.update(cx, |_, cx| cx.emit(AggregateEvent::Close))
                        },
                    )),
            )
            .children(tabs)
            .children(actions_below)
            .children(confirm)
            .child(
                div()
                    .flex()
                    .flex_1()
                    .min_w_0()
                    .min_h_0()
                    .child(body)
                    .children(aside),
            )
    }
}
