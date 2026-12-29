//! The message timeline for the phone apps: the core's flat items, dividers,
//! grouping and rich text turned into records the apps draw as they are.
//! Every rule (day and "New" dividers, grouping, the top edge, names, what a
//! relative time reads) is the core's; the text is localised here, so Swift
//! and Kotlin keep none of it.

use std::borrow::Cow;
use std::sync::Arc;

use domain::rich_view::{self, Flat, FlatKind, Role, SpanCx, TextNode};
use domain::timeline::{self as core, Item, TopEdge};
use domain::{
    ContentParser, ConversationId, DeliveryState, FileKind, Message, MessageWindow, WorkspaceState,
};
use jiff::tz::TimeZone;
use settings::Clock;

use crate::sidebar::SidebarKind;

/// What the app asks the timeline to show. The app keeps the conversation it
/// shows and the clock it reads; the core decides everything else.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct TimelineRequest {
    /// The conversation id, as passed to `Session.open`.
    pub conversation: String,
    /// Unix seconds "now": day labels and relative times read from it.
    pub now: i64,
    /// The IANA zone the person is in ("Europe/Madrid"). An unknown one reads
    /// as UTC.
    pub tz: String,
}

/// What sits above the first row, or in its place while there are none.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Enum)]
pub enum TopEdgeView {
    /// Nothing: rows are held but the first page has not landed.
    None,
    /// The first page is in flight.
    Loading { text: String },
    /// The first page failed: show `title` and `hint`, and a button reading
    /// `retry` that calls `Session.retry_history`.
    Failed {
        title: String,
        hint: String,
        retry: String,
    },
    /// History arrived and holds nothing.
    Empty { text: String },
    /// Older history exists: offer `Session.load_older` (or call it when the
    /// first row scrolls into view).
    LoadOlder,
    /// An older page is being fetched.
    LoadingOlder,
    /// The start of the conversation: draw its intro, `title` over `line`.
    Intro { title: String, line: String },
}

/// Where a message stands in being sent.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Enum)]
pub enum Delivery {
    Sent,
    Sending,
    /// It could not be sent: draw `text` under it; `note` follows it when the
    /// send was cut short by quitting and may have gone through.
    Failed {
        text: String,
        note: Option<String>,
    },
}

/// One styled stretch of text, with what a tap on it does.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct TextRun {
    pub text: String,
    pub bold: bool,
    pub italic: bool,
    pub strike: bool,
    pub underline: bool,
    /// Inline code: draw it monospaced on a chip.
    pub code: bool,
    /// The quiet "(edited)" mark: draw it in the muted colour.
    pub subtle: bool,
    pub target: Option<RunTarget>,
    /// The localized name of the tap's accessibility action ("Open link
    /// example.com", "Show Ana", "Open #general"); `Some` for a link, a person
    /// and a conversation (what `Workspaces.tap` acts on without more context).
    /// Apps add it as the run's custom action and keep no rule of their own.
    pub action_label: Option<String>,
}

/// What a tap on a run opens.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Enum)]
pub enum RunTarget {
    Link {
        url: String,
    },
    /// A person; `me` when it is the signed-in user.
    User {
        id: String,
        me: bool,
    },
    /// `@here`, `@channel`, `@everyone`.
    Broadcast,
    Group {
        id: String,
        me: bool,
    },
    Conversation {
        id: String,
    },
}

/// One block of a message body, with how deep it sits in quotes and cards.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct RunBlock {
    /// How many quotes enclose it: a border per level.
    pub quote: u8,
    /// How many cards enclose it: a box per level.
    pub card: u8,
    /// The colour of the innermost enclosing card (0xRRGGBB), when it has one.
    pub color: Option<u32>,
    pub kind: RunBlockKind,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Enum)]
pub enum RunBlockKind {
    Text {
        runs: Vec<TextRun>,
    },
    Heading {
        runs: Vec<TextRun>,
    },
    CardTitle {
        runs: Vec<TextRun>,
    },
    /// A muted line of context.
    Context {
        runs: Vec<TextRun>,
    },
    ListItem {
        /// "\u{2022}" or "1.".
        marker: String,
        indent: u8,
        runs: Vec<TextRun>,
    },
    CheckItem {
        indent: u8,
        checked: bool,
        runs: Vec<TextRun>,
    },
    /// Raw code; `lang` is the fence language when there is one.
    Code {
        lang: Option<String>,
        text: String,
    },
    Divider,
    /// A card field: a label over its value.
    Field {
        label: Vec<TextRun>,
        value: Vec<TextRun>,
    },
    TableRow {
        header: bool,
        cells: Vec<Vec<TextRun>>,
    },
    /// A picture. Pictures are not fetched yet: draw a placeholder reading
    /// `label`, with `alt` as its description.
    Image {
        alt: String,
        label: String,
    },
    /// A call card: draw a line reading `label`.
    Call {
        label: String,
    },
    /// What the app cannot show, as text.
    Fallback {
        text: String,
    },
}

/// What kind of file an attachment is, for its icon.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FilePartKind {
    Image,
    Video,
    Audio,
    Pdf,
    Snippet,
    List,
    Canvas,
    Other,
}

/// An attachment as a placeholder: its name and kind, nothing fetched.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FilePart {
    pub name: String,
    pub kind: FilePartKind,
    /// Localised: "Image", "PDF", ... or "Removed file".
    pub kind_label: String,
    /// The text a screen reader says for it: "PDF: plan.pdf".
    pub a11y_label: String,
    /// The file was deleted.
    pub removed: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct ReactionView {
    /// The glyph, or `:shortcode:` for a custom emoji.
    pub emoji: String,
    pub count: u32,
    /// The signed-in user reacted.
    pub mine: bool,
    /// The text a screen reader says for it: "🎉 2".
    pub a11y_label: String,
}

/// The "N replies" row under a thread root.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct ThreadSummaryView {
    /// The thread's root, the ts the app opens it by.
    pub root_ts: String,
    pub reply_count: u32,
    /// Localised: "1 reply" or "3 replies".
    pub text: String,
    /// Localised relative time of the latest reply ("2 minutes ago"); empty
    /// when unknown.
    pub latest: String,
    /// Who replied, as names (the first few).
    pub authors: Vec<String>,
}

/// The line above a thread reply that was also sent to the conversation.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct BroadcastContext {
    /// The thread's root, the ts the app opens it by.
    pub root_ts: String,
    /// Localised: "Replied to a thread: <start of the root>".
    pub text: String,
}

/// One message row, ready to draw.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct MessageRow {
    /// The message's ts, what the app passes back to act on it.
    pub ts: String,
    /// The author's name; the neutral placeholder while nobody could name them.
    pub author: String,
    /// The author's id, `None` for a post without one.
    pub author_id: Option<String>,
    pub initials: String,
    /// The time of day, in the request's zone.
    pub time_text: String,
    /// Draw it without a header: grouped under the row above, or a notice.
    pub grouped: bool,
    /// A system line ("Ann started a call"): muted, no avatar.
    pub notice: bool,
    /// A thread reply also sent to the conversation.
    pub broadcast: bool,
    /// Only the person sees it.
    pub ephemeral: bool,
    /// The muted line under a private reply; `Some` when `ephemeral`.
    pub ephemeral_text: Option<String>,
    /// The context line above a broadcast reply, naming its thread.
    pub broadcast_context: Option<BroadcastContext>,
    /// The message mentions the signed-in user: draw it on the mention ground.
    pub mentions_me: bool,
    pub edited: bool,
    pub delivery: Delivery,
    /// The client id of a message still in the outbox (sending or failed):
    /// what `retry_send` and `discard_send` take. `None` once it is sent.
    pub client_id: Option<String>,
    /// Localised, one phrase for a screen reader: author, time, text, state,
    /// attachments, reactions, replies. Read it as is.
    pub a11y_name: String,
    pub blocks: Vec<RunBlock>,
    pub files: Vec<FilePart>,
    pub reactions: Vec<ReactionView>,
    pub thread: Option<ThreadSummaryView>,
}

// The variants cross the bridge as they are: a box would not.
#[allow(clippy::large_enum_variant)]
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Enum)]
pub enum TimelineItemKind {
    /// A day divider; `label` is "Today", "Yesterday" or the date.
    Day {
        label: String,
    },
    /// The "New" divider.
    New {
        text: String,
    },
    Message {
        row: MessageRow,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct TimelineItem {
    /// Stable across updates: `d/<date>`, `new`, `c/<client id>` or
    /// `m/<ts>`. A sent message keeps its key when the server confirms it.
    /// Use it as the list identity.
    pub key: String,
    pub kind: TimelineItemKind,
}

/// The navigation bar of a conversation, the same for both apps.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct ConversationHeader {
    pub kind: SidebarKind,
    /// "42 members" for a channel or group, the presence of a direct
    /// message's peer; empty when unknown.
    pub subtitle: String,
}

/// The timeline as it stands now.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct TimelineView {
    pub conversation: String,
    pub top: TopEdgeView,
    /// Oldest first.
    pub items: Vec<TimelineItem>,
    /// The rows end at the newest message (not a window detached from it).
    pub live: bool,
    /// Unix seconds when a text on show next changes: a status ending, a
    /// relative time stepping on, or midnight moving "Today". Pull the
    /// timeline again then (one deadline, no timer to repeat); `None` when
    /// nothing changes by itself.
    pub refresh_at: Option<i64>,
    /// Where to scroll after `Session.focus_message`: set once the message's
    /// row is in `items`, until the conversation is focused or blurred again.
    /// Scroll when `seq` differs from the one you last handled.
    pub scroll_to: Option<ScrollTo>,
    /// What the navigation bar says under the name; `None` for a conversation
    /// the core does not know.
    #[uniffi(default = None)]
    pub header: Option<ConversationHeader>,
}

/// A jump to one row of the timeline.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct ScrollTo {
    /// The `key` of the row to bring into view; built by the core.
    pub key: String,
    /// Counts the jumps of the session, so jumping to the same row again
    /// scrolls again.
    pub seq: u64,
}

/// The zone `name` names; UTC for one nobody knows.
pub(crate) fn zone(name: &str) -> TimeZone {
    TimeZone::get(name).unwrap_or_else(|_| {
        log::warn!("unknown time zone {name:?}, reading as UTC");
        TimeZone::UTC
    })
}

/// What the timeline needs besides the state.
pub(crate) struct Cx<'a> {
    pub parser: &'a dyn ContentParser,
    pub localizer: &'a i18n::Localizer,
    pub clock: Clock,
}

/// The timeline of `request.conversation` in `state`.
pub(crate) fn view(
    state: &WorkspaceState,
    request: &TimelineRequest,
    tz: &TimeZone,
    cx: &Cx,
) -> TimelineView {
    let l = cx.localizer;
    let c = ConversationId(Arc::from(request.conversation.as_str()));
    let window = state.windows.get(&c);
    let marker = state.opened_marker(&c).flatten();
    let (layout, top) = core::layout(
        window,
        core::history_status(state, &c),
        marker.as_ref(),
        state.self_user.as_ref(),
        tz,
        request.now,
    );
    let msgs = window.map_or(&[][..], MessageWindow::messages);
    let items = items(state, msgs, &layout, request.now, tz, cx);
    let refresh_at = window.and_then(|w| {
        core::next_change(
            w,
            |u| state.members.get(u),
            state.caps.threads,
            request.now,
            tz,
        )
    });
    TimelineView {
        conversation: request.conversation.clone(),
        top: top_edge(top, state, &c, l),
        items,
        live: window.is_none_or(MessageWindow::is_live),
        refresh_at,
        scroll_to: None,
        header: state.conversations.get(&c).map(|c| header(state, c, l)),
    }
}

/// The start of a conversation. The core's channel line announces actions,
/// and the phones offer none under it.
fn intro(state: &WorkspaceState, c: &domain::Conversation, l: &i18n::Localizer) -> TopEdgeView {
    use domain::ConversationKind as K;
    let mut intro = core::intro_text(Some(state), c, l);
    if matches!(c.kind, K::Channel | K::PrivateChannel) {
        intro.line = l
            .format("mobile", "mobile-channel-intro-line", None)
            .into_owned();
    }
    TopEdgeView::Intro {
        title: intro.title,
        line: intro.line,
    }
}

pub(crate) fn header(
    state: &WorkspaceState,
    c: &domain::Conversation,
    l: &i18n::Localizer,
) -> ConversationHeader {
    use domain::ConversationKind as K;
    let kind = match c.kind {
        K::Channel => SidebarKind::Channel,
        K::PrivateChannel => SidebarKind::PrivateChannel,
        K::Direct => SidebarKind::Direct,
        K::Group => SidebarKind::Group,
    };
    let subtitle = match c.kind {
        K::Direct => domain::sidebar::peer_presence(state, c).map(|p| {
            let id = match p {
                domain::sidebar::Presence::Active => "mobile-profile-presence-active",
                domain::sidebar::Presence::Away => "mobile-profile-presence-away",
            };
            l.format("mobile", id, None).into_owned()
        }),
        K::Channel | K::PrivateChannel | K::Group => c.member_count.map(|n| {
            let mut a = i18n::FluentArgs::new();
            a.set("total", f64::from(n));
            l.format("mobile", "mobile-header-members", Some(&a))
                .into_owned()
        }),
    };
    ConversationHeader {
        kind,
        subtitle: subtitle.unwrap_or_default(),
    }
}

/// The rows of `msgs` with their dividers: the one builder of the timeline
/// and of a thread's replies.
pub(crate) fn items(
    state: &WorkspaceState,
    msgs: &[Message],
    layout: &[core::RowLayout],
    now: i64,
    tz: &TimeZone,
    cx: &Cx,
) -> Vec<TimelineItem> {
    let l = cx.localizer;
    core::items(msgs, layout, tz)
        .into_iter()
        .map(|item| TimelineItem {
            key: item.key().to_string(),
            kind: match item {
                Item::Day { label, .. } => TimelineItemKind::Day {
                    label: core::day_text(label, tz, l),
                },
                Item::New => TimelineItemKind::New {
                    text: core::new_divider_text(l).into_owned(),
                },
                Item::Message { m, layout } => TimelineItemKind::Message {
                    row: row(state, msgs, m, layout.grouped, now, tz, cx),
                },
            },
        })
        .collect()
}

pub(crate) fn top_edge(
    top: TopEdge,
    state: &WorkspaceState,
    conversation: &ConversationId,
    l: &i18n::Localizer,
) -> TopEdgeView {
    match top {
        TopEdge::None => TopEdgeView::None,
        TopEdge::Loading => TopEdgeView::Loading {
            text: core::loading_text(l).into_owned(),
        },
        TopEdge::Failed => TopEdgeView::Failed {
            title: core::load_error_title(l).into_owned(),
            hint: core::load_error_hint(l).into_owned(),
            retry: core::retry_text(l).into_owned(),
        },
        // A channel with nothing in it is at its start: the same intro.
        TopEdge::Empty => match state.conversations.get(conversation).filter(|c| {
            matches!(
                c.kind,
                domain::ConversationKind::Channel | domain::ConversationKind::PrivateChannel
            )
        }) {
            Some(c) => intro(state, c, l),
            None => TopEdgeView::Empty {
                text: core::empty_text(l).into_owned(),
            },
        },
        TopEdge::LoadOlder => TopEdgeView::LoadOlder,
        TopEdge::LoadingOlder => TopEdgeView::LoadingOlder,
        TopEdge::Intro => state
            .conversations
            .get(conversation)
            .map_or(TopEdgeView::None, |c| intro(state, c, l)),
    }
}

pub(crate) fn text(l: &i18n::Localizer, id: &str, args: Option<&i18n::FluentArgs>) -> String {
    l.format("mobile", id, args).into_owned()
}

pub(crate) fn row(
    state: &WorkspaceState,
    msgs: &[Message],
    m: &Message,
    grouped: bool,
    now: i64,
    tz: &TimeZone,
    cx: &Cx,
) -> MessageRow {
    let l = cx.localizer;
    let member = m.author.as_ref().and_then(|u| state.members.get(u));
    let author = core::author_name(member, l);
    let time_text = core::format_time(&m.id.ts, cx.clock, tz, l);
    let edited = m.edited.is_some();
    let delivery = match &m.state {
        DeliveryState::Delivered => Delivery::Sent,
        DeliveryState::Pending => Delivery::Sending,
        DeliveryState::Failed(_) => Delivery::Failed {
            text: core::not_sent_text(l).into_owned(),
            note: core::failed_note(&m.state, l).map(Cow::into_owned),
        },
    };
    let blocks = blocks(state, m, edited, tz, cx);
    let files: Vec<FilePart> = m.files.iter().map(|f| file(f, l)).collect();
    let reactions: Vec<ReactionView> = domain::reactions::pills_of(m, |_| None)
        .into_iter()
        .map(|p| {
            let emoji = domain::reactions::glyph(&p.emoji);
            let mut a = i18n::FluentArgs::new();
            a.set("emoji", emoji.clone());
            a.set("count", i64::from(p.count));
            ReactionView {
                a11y_label: text(l, "mobile-timeline-a11y-reaction", Some(&a)),
                emoji,
                count: p.count,
                mine: p.me,
            }
        })
        .collect();
    let thread = state
        .caps
        .threads
        .then(|| domain::threads::summary_for(m, now, l))
        .flatten()
        .map(|s| ThreadSummaryView {
            root_ts: m.id.ts.0.to_string(),
            reply_count: m.reply_count,
            text: s.label,
            latest: s.latest,
            authors: domain::threads::summary_author_names(m, |u| state.members.get(u), l)
                .iter()
                .map(|n| n.to_string())
                .collect(),
        });
    let ephemeral_text = m.ephemeral.then(|| core::ephemeral_text(l).into_owned());
    let broadcast_context = broadcast_context(state, msgs, m, cx);
    let a11y_name = a11y(
        m,
        &author,
        &time_text,
        &delivery,
        &Extras {
            ephemeral_text: ephemeral_text.as_deref(),
            broadcast_context: broadcast_context.as_ref().map(|b| b.text.as_str()),
            files: &files,
            reactions: &reactions,
            thread: thread.as_ref(),
        },
        l,
    );
    MessageRow {
        ts: m.id.ts.0.to_string(),
        initials: domain::initials(&author),
        author: author.to_string(),
        author_id: m.author.as_ref().map(|u| u.0.to_string()),
        time_text,
        grouped,
        notice: m.notice,
        broadcast: m.broadcast,
        ephemeral: m.ephemeral,
        ephemeral_text,
        broadcast_context,
        mentions_me: core::mentions_user(m, state.self_user.as_ref()),
        edited,
        client_id: match &m.state {
            DeliveryState::Delivered => None,
            _ => m.client_msg_id.as_ref().map(|c| c.0.to_string()),
        },
        delivery,
        a11y_name,
        blocks,
        files,
        reactions,
        thread,
    }
}

/// What the phrase reads besides the message and its state.
struct Extras<'a> {
    ephemeral_text: Option<&'a str>,
    broadcast_context: Option<&'a str>,
    files: &'a [FilePart],
    reactions: &'a [ReactionView],
    thread: Option<&'a ThreadSummaryView>,
}

/// The line above a broadcast reply: the root's start, found in the window.
fn broadcast_context(
    state: &WorkspaceState,
    msgs: &[Message],
    m: &Message,
    cx: &Cx,
) -> Option<BroadcastContext> {
    if !m.broadcast || !state.caps.threads {
        return None;
    }
    let root_ts = m.thread_root.clone()?;
    let snippet = msgs
        .iter()
        .find(|r| r.id.ts == root_ts)
        .map(|r| core::preview_text(cx.parser, r, &state.user_groups));
    Some(BroadcastContext {
        root_ts: root_ts.0.to_string(),
        text: core::broadcast_context_text(snippet.as_deref(), cx.localizer),
    })
}

fn a11y(
    m: &Message,
    author: &str,
    time: &str,
    delivery: &Delivery,
    extras: &Extras,
    l: &i18n::Localizer,
) -> String {
    let mut args = i18n::FluentArgs::new();
    args.set("author", author.to_string());
    args.set("time", time.to_string());
    let mut parts = vec![if m.notice {
        // A notice has no author: its text is what is read.
        core::row_name(m, &Arc::<str>::from(author)).to_string()
    } else {
        text(l, "mobile-timeline-a11y-head", Some(&args))
    }];
    if let Some(b) = extras.broadcast_context {
        parts.push(b.to_string());
    }
    if !m.plain.is_empty() && !m.notice {
        parts.push(m.plain.to_string());
    }
    if m.edited.is_some() {
        parts.push(core::edited_text(l).into_owned());
    }
    if let Some(e) = extras.ephemeral_text {
        parts.push(e.to_string());
    }
    match delivery {
        Delivery::Sent => {}
        Delivery::Sending => parts.push(text(l, "mobile-timeline-sending", None)),
        Delivery::Failed { text, note } => {
            parts.push(text.clone());
            parts.extend(note.clone());
        }
    }
    parts.extend(extras.files.iter().map(|f| f.a11y_label.clone()));
    parts.extend(extras.reactions.iter().map(|r| r.a11y_label.clone()));
    if let Some(t) = extras.thread {
        parts.push(t.text.clone());
    }
    parts
        .iter()
        .map(|p| p.trim_end_matches('.'))
        .filter(|p| !p.is_empty())
        .collect::<Vec<_>>()
        .join(". ")
}

fn file(f: &domain::FileRef, l: &i18n::Localizer) -> FilePart {
    let (kind, id) = match f.kind {
        FileKind::Image => (FilePartKind::Image, "mobile-timeline-file-image"),
        FileKind::Video => (FilePartKind::Video, "mobile-timeline-file-video"),
        FileKind::Audio => (FilePartKind::Audio, "mobile-timeline-file-audio"),
        FileKind::Pdf => (FilePartKind::Pdf, "mobile-timeline-file-pdf"),
        FileKind::Snippet => (FilePartKind::Snippet, "mobile-timeline-file-snippet"),
        FileKind::List => (FilePartKind::List, "mobile-timeline-file-list"),
        FileKind::Canvas => (FilePartKind::Canvas, "mobile-timeline-file-canvas"),
        FileKind::Other => (FilePartKind::Other, "mobile-timeline-file-other"),
    };
    let id = if f.tombstone {
        "mobile-timeline-file-removed"
    } else {
        id
    };
    let name = f.display_name().to_string();
    let kind_label = text(l, id, None);
    let mut a = i18n::FluentArgs::new();
    a.set("kind", kind_label.clone());
    a.set("name", name.clone());
    FilePart {
        a11y_label: text(l, "mobile-timeline-a11y-file", Some(&a)),
        name,
        kind,
        kind_label,
        removed: f.tombstone,
    }
}

/// The body of `m` as blocks of runs; the "(edited)" mark ends the last run.
fn blocks(
    state: &WorkspaceState,
    m: &Message,
    edited: bool,
    tz: &TimeZone,
    cx: &Cx,
) -> Vec<RunBlock> {
    let span = SpanCx {
        source: state,
        localizer: cx.localizer,
        tz,
        clock: cx.clock,
        custom_emoji_images: false,
    };
    let rich = cx.parser.parse(m);
    let mut nodes: Vec<rich_view::Node> = rich
        .blocks
        .iter()
        .map(|b| rich_view::block_node(b, &span))
        .collect();
    if edited {
        rich_view::append_suffix(&mut nodes, &core::edited_text(cx.localizer));
    }
    rich_view::flatten(nodes, cx.localizer)
        .into_iter()
        .map(|f| block(f, cx.localizer))
        .collect()
}

pub(crate) fn block(f: Flat, l: &i18n::Localizer) -> RunBlock {
    let kind = match f.kind {
        FlatKind::Text(t) => RunBlockKind::Text { runs: runs(&t, l) },
        FlatKind::Heading(t) => RunBlockKind::Heading { runs: runs(&t, l) },
        FlatKind::CardTitle(t) => RunBlockKind::CardTitle { runs: runs(&t, l) },
        FlatKind::Context(t) => RunBlockKind::Context { runs: runs(&t, l) },
        FlatKind::ListItem {
            marker,
            indent,
            text,
        } => RunBlockKind::ListItem {
            marker,
            indent,
            runs: runs(&text, l),
        },
        FlatKind::CheckItem {
            indent,
            checked,
            text,
        } => RunBlockKind::CheckItem {
            indent,
            checked,
            runs: runs(&text, l),
        },
        FlatKind::Code { lang, text, .. } => RunBlockKind::Code {
            lang: lang.map(|l| l.to_string()),
            text: text.to_string(),
        },
        FlatKind::Divider => RunBlockKind::Divider,
        FlatKind::Field { label, value } => RunBlockKind::Field {
            label: runs(&label, l),
            value: runs(&value, l),
        },
        FlatKind::TableRow { header, cells } => RunBlockKind::TableRow {
            header,
            cells: cells.iter().map(|c| runs(c, l)).collect(),
        },
        FlatKind::Image { alt, .. } => RunBlockKind::Image {
            alt,
            label: text(l, "mobile-timeline-image", None),
        },
        FlatKind::Call(c) => RunBlockKind::Call {
            label: match c.title.as_deref().filter(|t| !t.is_empty()) {
                Some(title) => {
                    let mut a = i18n::FluentArgs::new();
                    a.set("title", title.to_string());
                    text(l, "mobile-timeline-call-titled", Some(&a))
                }
                None => text(l, "mobile-timeline-call", None),
            },
        },
        FlatKind::Fallback(t) => RunBlockKind::Fallback {
            text: match t.is_empty() {
                true => text(l, "mobile-timeline-unsupported", None),
                false => {
                    let mut a = i18n::FluentArgs::new();
                    a.set("text", t);
                    text(l, "mobile-timeline-unsupported-text", Some(&a))
                }
            },
        },
    };
    RunBlock {
        quote: f.quote,
        card: f.card,
        color: f.color,
        kind,
    }
}

fn runs(t: &TextNode, l: &i18n::Localizer) -> Vec<TextRun> {
    t.runs()
        .into_iter()
        .map(|(text, style, role)| {
            let target = role.and_then(target);
            TextRun {
                action_label: target.as_ref().and_then(|t| action_label(t, text, l)),
                target,
                text: text.to_string(),
                bold: style.bold,
                italic: style.italic,
                strike: style.strike,
                underline: style.underline,
                code: matches!(role, Some(Role::Code)),
                subtle: matches!(role, Some(Role::Subtle)),
            }
        })
        .collect()
}

/// The accessibility action name of a tap on the run `text` with `target`;
/// `None` for a target whose tap does nothing (`@here`, a user group, a
/// link the core refuses such as `javascript:`).
fn action_label(target: &RunTarget, run_text: &str, l: &i18n::Localizer) -> Option<String> {
    let (id, name) = match target {
        RunTarget::Link { url } => {
            let openable = match domain::links::classify(url) {
                domain::links::Link::Parla(_) => true,
                domain::links::Link::Web(_) | domain::links::Link::External(_) => {
                    matches!(
                        domain::links::open_link(url),
                        domain::links::LinkAction::OpenExternal(_)
                    )
                }
                // A provider's own app link opens only when a workspace
                // matches it, which a run cannot tell.
                domain::links::Link::Scheme(_) | domain::links::Link::Ignored => false,
            };
            if !openable {
                return None;
            }
            let host = url::Url::parse(url)
                .ok()
                .and_then(|u| u.host_str().map(str::to_string));
            let shown = host.unwrap_or_else(|| url.trim_start_matches("mailto:").to_string());
            ("mobile-timeline-action-link", shown)
        }
        RunTarget::User { .. } => (
            "mobile-timeline-action-user",
            run_text.trim_start_matches('@').to_string(),
        ),
        RunTarget::Conversation { .. } => {
            ("mobile-timeline-action-conversation", run_text.to_string())
        }
        RunTarget::Broadcast | RunTarget::Group { .. } => return None,
    };
    let mut a = i18n::FluentArgs::new();
    a.set("name", name);
    Some(text(l, id, Some(&a)))
}

fn target(r: &Role) -> Option<RunTarget> {
    Some(match r {
        Role::Link(url) => RunTarget::Link {
            url: url.to_string(),
        },
        Role::Mention { me, user: Some(id) } => RunTarget::User {
            id: id.0.to_string(),
            me: *me,
        },
        Role::Mention { user: None, .. } => RunTarget::Broadcast,
        Role::Group { me, id } => RunTarget::Group {
            id: id.to_string(),
            me: *me,
        },
        Role::Conversation(id) => RunTarget::Conversation {
            id: id.0.to_string(),
        },
        Role::Code | Role::CustomEmoji(_) | Role::Subtle => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use domain::test_support::{cmid, conv, msg, uid};
    use domain::{Input, PlainParser, reduce};
    use domain::{OutboxItem, OutboxState};

    /// The timeline of C1 after the cache painted `sent` and the outbox
    /// loaded `queue`.
    fn view_of(sent: Vec<Message>, queue: Vec<OutboxItem>) -> TimelineView {
        let mut state = WorkspaceState::new(settings::WorkspaceKey::new("fake", "acme"), 100);
        state.self_user = Some(uid("U1"));
        reduce(
            &mut state,
            Input::CacheLoaded {
                conversations: vec![conv("C1", "general")],
                members: vec![],
                conversation: Some(ConversationId(Arc::from("C1"))),
                messages: sent,
            },
        );
        reduce(&mut state, Input::OutboxLoaded(queue));
        let l = crate::localizer_for("en");
        let cx = Cx {
            parser: &PlainParser,
            localizer: &l,
            clock: Clock::H24,
        };
        let request = TimelineRequest {
            conversation: "C1".into(),
            now: 1_700_000_200,
            tz: "UTC".into(),
        };
        view(&state, &request, &TimeZone::UTC, &cx)
    }

    fn deliveries(v: &TimelineView) -> Vec<(Delivery, String)> {
        v.items
            .iter()
            .filter_map(|i| match &i.kind {
                TimelineItemKind::Message { row } => {
                    Some((row.delivery.clone(), row.a11y_name.clone()))
                }
                _ => None,
            })
            .collect()
    }

    #[test]
    fn delivery_reads_sending_or_a_localised_failure_never_the_raw_reason() {
        let item = |id: &str, secs: i64, state: OutboxState| OutboxItem {
            id: cmid(id),
            conversation: ConversationId(Arc::from("C1")),
            thread: None,
            broadcast: false,
            text: Arc::from(id),
            created_ms: (1_700_000_000 + secs) * 1000,
            attempts: 0,
            state,
        };
        let sent = msg("C1", "1699999000.000000", "d");
        let d = deliveries(&view_of(
            vec![sent],
            vec![
                item("queued", 1, OutboxState::Queued),
                item(
                    "failed",
                    2,
                    OutboxState::Failed("HTTP 500 secret detail".into()),
                ),
                // Sending when the app quit: it may have gone through.
                item("cut", 3, OutboxState::Sending),
            ],
        ));
        assert_eq!(d.len(), 4);
        assert_eq!(d[0].0, Delivery::Sent);
        assert_eq!(d[1].0, Delivery::Sending);
        assert!(d[1].1.contains("Sending"), "{}", d[1].1);
        assert_eq!(
            d[2].0,
            Delivery::Failed {
                text: "Not sent.".into(),
                note: None
            }
        );
        assert!(!d[2].1.contains("secret"), "{}", d[2].1);
        assert!(d[2].1.contains("Not sent"), "{}", d[2].1);
        let Delivery::Failed { note: Some(n), .. } = &d[3].0 else {
            panic!("a failed send with a note");
        };
        assert!(n != domain::RESTART_REASON && d[3].1.contains(n.trim_end_matches('.')));
    }
}
