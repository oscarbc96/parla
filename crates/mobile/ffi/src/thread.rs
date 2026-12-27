//! A thread's replies for the phone apps: the root row, the replies as the
//! timeline's items (same row builder, same day dividers), the top edge and
//! the text around them. The core's rules decide everything; the text is
//! localised here.

use std::collections::HashSet;
use std::sync::Arc;

use domain::timeline::{self as core, HistoryStatus, TopEdge};
use domain::{ConversationId, MessageId, MessageTs, MessageWindow, WorkspaceState};
use jiff::tz::TimeZone;

use crate::timeline::{Cx, MessageRow, ScrollTo, TimelineItem, TimelineItemKind, TopEdgeView};

/// What the app asks a thread view to show.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct ThreadRequest {
    /// The conversation id the thread belongs to.
    pub conversation: String,
    /// The ts of the thread's root message.
    pub root: String,
    /// Unix seconds "now": day labels and relative times read from it.
    pub now: i64,
    /// The IANA zone the person is in. An unknown one reads as UTC.
    pub tz: String,
}

/// A thread as it stands now.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct ThreadView {
    /// The root message; `None` until it is known (the thread was opened from
    /// a link and its first page has not landed).
    pub root: Option<MessageRow>,
    /// Loading while the replies are in flight, failed (retry with
    /// `Session.retry_thread`), or none. The core fetches one page of replies
    /// and offers no older one: there is no `LoadOlder` here.
    pub top: TopEdgeView,
    /// The replies, oldest first, with day dividers.
    pub items: Vec<TimelineItem>,
    /// Where to scroll after `Session.open_thread` with a reply: once the
    /// reply's row is in `items`. Scroll when `seq` differs from the one you
    /// last handled; the key is built by the core.
    pub scroll_to: Option<ScrollTo>,
    /// "Thread in #general", localised.
    pub title: String,
    /// Unix seconds when a text on show next changes; pull the view again
    /// then. `None` when nothing changes by itself.
    pub refresh_at: Option<i64>,
    /// The replies end at the newest one.
    pub live: bool,
    /// "Thread", for an app that shows the conversation under it (`subtitle`)
    /// instead of `title`.
    #[uniffi(default = "")]
    pub heading: String,
    /// The conversation, "#general" for a channel.
    #[uniffi(default = "")]
    pub subtitle: String,
}

pub(crate) fn root_id(conversation: &str, root: &str) -> MessageId {
    MessageId {
        conversation: ConversationId(Arc::from(conversation)),
        ts: MessageTs(Arc::from(root)),
    }
}

/// The name a thread's title and the composer's also-send line give its
/// conversation: `#general`, or what the sidebar calls a direct or group
/// message. Never a provider id.
pub(crate) fn conversation_name(
    state: &WorkspaceState,
    c: &ConversationId,
    l: &i18n::Localizer,
) -> String {
    use domain::ConversationKind as K;
    use domain::sidebar::{MemberIndex, conversation_label, label_text, unknown_name};
    let Some(c) = state.conversations.get(c) else {
        return unknown_name(l);
    };
    if matches!(c.kind, K::Channel | K::PrivateChannel)
        && let Some(name) = domain::placeholder_conversation(c.kind, &c.name)
    {
        return name;
    }
    // The index is only read for a group whose members have no names.
    let index = if c.kind == K::Group && domain::sidebar::group_member_names(state, c).is_none() {
        MemberIndex::build(state)
    } else {
        MemberIndex::default()
    };
    label_text(&conversation_label(state, &index, c), &unknown_name(l)).to_string()
}

/// The thread of `request` in `state`; `failed` holds the roots whose replies
/// could not be fetched.
pub(crate) fn view(
    state: &WorkspaceState,
    request: &ThreadRequest,
    failed: &HashSet<MessageId>,
    tz: &TimeZone,
    cx: &Cx,
) -> ThreadView {
    let l = cx.localizer;
    let id = root_id(&request.conversation, &request.root);
    let c = id.conversation.clone();
    let window = state.threads.get(&id);
    let replies = window.map(|t| &t.replies);
    let was_failed = failed.contains(&id);
    let (layout, edge) = core::layout(
        replies,
        HistoryStatus {
            pending: !was_failed,
            failed: was_failed,
            loading_older: false,
        },
        None,
        state.self_user.as_ref(),
        tz,
        request.now,
    );
    let msgs = replies.map_or(&[][..], MessageWindow::messages);
    let top = match edge {
        // A thread has no history before its first reply and no intro.
        TopEdge::Intro | TopEdge::Empty | TopEdge::LoadOlder | TopEdge::LoadingOlder => {
            TopEdgeView::None
        }
        e => crate::timeline::top_edge(e, state, &c, l),
    };
    let items = crate::timeline::items(state, msgs, &layout, request.now, tz, cx);
    let root = window
        .and_then(|t| t.root.as_ref())
        .map(|m| crate::timeline::row(state, msgs, m, false, request.now, tz, cx));
    let refresh_at = replies.and_then(|w| {
        core::next_change(
            w,
            |u| state.members.get(u),
            state.caps.threads,
            request.now,
            tz,
        )
    });
    let mut a = i18n::FluentArgs::new();
    let name = conversation_name(state, &c, l);
    a.set("conversation", name.clone());
    ThreadView {
        root,
        top,
        items,
        scroll_to: None,
        title: l
            .format("mobile", "mobile-thread-title", Some(&a))
            .into_owned(),
        refresh_at,
        live: replies.is_none_or(MessageWindow::is_live),
        heading: l
            .format("mobile", "mobile-thread-heading", None)
            .into_owned(),
        subtitle: name,
    }
}

/// The key of the row of the reply `ts` in `items`.
pub(crate) fn row_key(items: &[TimelineItem], ts: &str) -> Option<String> {
    items
        .iter()
        .find(|i| matches!(&i.kind, TimelineItemKind::Message { row } if row.ts == ts))
        .map(|i| i.key.clone())
}
