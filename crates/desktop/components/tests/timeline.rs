use crate::common;
use crate::common::{
    Mode, advance, assert_ground_covers_skeleton, assert_hello, assert_no_frames, mid_fade,
    past_base,
};

use std::sync::Arc;
use std::time::Duration;

use components::{
    DeleteMessage, EditMessage, MarkUnread, Timeline, TimelineEvent, TimelineSource, author_name,
    format_time, group_flags, user_name,
};
use domain::test_support::{cid, member, msg, uid};
use domain::{
    Capabilities, ConversationId, DeliveryState, HistoryPage, Input, Member, Message, MessageId,
    MessageWindow, UserId, WorkspaceState, reduce,
};
use gpui::BorrowAppContext as _;
use gpui::{
    App, AppContext as _, Entity, Focusable as _, ScrollDelta, ScrollEvent, ScrollSource,
    TestAppContext, point, px,
};
use jiff::tz::TimeZone;
use settings::{Clock, WorkspaceKey};

pub(crate) fn m(t: &str, author: &str) -> Message {
    let mut x = msg("C1", t, "hi");
    x.author = Some(uid(author));
    x
}

#[test]
fn grouping_rules() {
    let msgs = vec![
        m("1000.000001", "u1"),
        m("1100.000001", "u1"), // same author, 100 s: grouped
        m("1500.000001", "u1"), // 400 s after previous: new group
        m("1520.000001", "u2"), // other author: new group
        m("1530.000001", "u1"), // other author again: new group
    ];
    assert_eq!(group_flags(&msgs), [false, true, false, false, false]);
    assert!(group_flags(&[]).is_empty());
}

/// A provider notice (such as "Alice started a call") has no header and no
/// avatar: it never reads as "Unknown". The message after it starts its own
/// group.
#[test]
fn notices_are_headerless() {
    let mut notice = m("1010.000001", "u1");
    notice.author = None;
    notice.notice = true;
    let msgs = vec![m("1000.000001", "u1"), notice, m("1020.000001", "u1")];
    assert_eq!(group_flags(&msgs), [false, true, false]);
    assert!(components::headerless(&msgs[1]));
    assert!(!components::headerless(&msgs[0]));
}

/// An imported notice can keep its person as author ("Ana joined the
/// channel"); Ana's next message still shows her header instead of grouping
/// under the muted line.
#[test]
fn a_message_after_an_authored_notice_shows_its_header() {
    let mut notice = m("1000.000001", "u1");
    notice.notice = true;
    let msgs = vec![notice, m("1010.000001", "u1")];
    assert_eq!(group_flags(&msgs), [true, false]);
}

/// An authorless message that is not a notice (a webhook post) keeps its
/// header and does not group under the previous person.
#[test]
fn authorless_non_notices_keep_their_header() {
    let mut hook = m("1010.000001", "u1");
    hook.author = None;
    let msgs = vec![m("1000.000001", "u1"), hook];
    assert_eq!(group_flags(&msgs), [false, false]);
    assert!(!components::headerless(&msgs[1]));
}

/// A notice shows no author, so its row is named by its text.
#[test]
fn a_notice_row_is_named_by_its_text() {
    let author = gpui::SharedString::from("Ana");
    let mut notice = m("1010.000001", "u1");
    notice.author = None;
    notice.notice = true;
    notice.plain = "Ana started a call".into();
    assert_eq!(
        components::row_name(&notice, &author).as_ref(),
        "Ana started a call"
    );
    assert_eq!(
        components::row_name(&m("1000.000001", "u1"), &author).as_ref(),
        "Ana"
    );
}

/// A pending row sits below a confirmed one that the server stamped later:
/// it joins that group (same author) instead of showing a header that
/// vanishes once it is confirmed. A confirmed row never groups backwards.
#[test]
fn local_rows_join_the_group_above_on_a_negative_gap() {
    let mut pending = m("1000.000001", "u1");
    pending.state = DeliveryState::Pending;
    let mut failed = m("990.000001", "u1");
    failed.state = DeliveryState::Failed("no".into());
    let msgs = vec![m("1005.000001", "u1"), pending, failed];
    assert_eq!(group_flags(&msgs), [false, true, true]);
    let back = vec![m("1005.000001", "u1"), m("1000.000001", "u1")];
    assert_eq!(group_flags(&back), [false, false]);
    let mut other = m("1000.000001", "u2");
    other.state = DeliveryState::Pending;
    assert_eq!(
        group_flags(&[m("1005.000001", "u1"), other]),
        [false, false]
    );
}

#[test]
fn unresolved_ids_show_a_placeholder_never_the_raw_id() {
    let l = common::en();
    assert_eq!(author_name(None, &l).as_ref(), "Unknown");
    assert_eq!(user_name(None, &l), "Unknown");
    let known = member("U0ABC123", "Ana Reyes");
    assert_eq!(author_name(Some(&known), &l).as_ref(), "Ana Reyes");
    assert_eq!(user_name(Some(&known), &l), "Ana Reyes");
}

#[test]
fn handle_only_member_shows_the_handle() {
    let l = common::en();
    let mut h = member("U0ABC123", "");
    h.display_name = "".into();
    h.real_name = "".into();
    h.handle = "ana".into();
    assert_eq!(author_name(Some(&h), &l).as_ref(), "ana");
    assert_eq!(user_name(Some(&h), &l), "ana");
}

#[test]
fn clock_format_follows_settings() {
    let utc = TimeZone::UTC;
    // 1_700_000_000 = 2023-11-14 22:13:20 UTC
    let t = domain::test_support::ts("1700000000.000100");
    assert_eq!(format_time(&t, Clock::H24, &utc, &common::en()), "22:13");
    assert_eq!(
        format_time(&t, Clock::H12, &utc, &common::en()),
        "10:13\u{202f}PM"
    );
    let bad = domain::test_support::ts("nope");
    assert_eq!(format_time(&bad, Clock::H24, &utc, &common::en()), "");
}

pub(crate) struct Src {
    pub(crate) state: WorkspaceState,
    me: UserId,
    caps: Capabilities,
    loads: Vec<ConversationId>,
    edits: Vec<(MessageId, String)>,
    deletes: Vec<MessageId>,
    unreads: Vec<MessageId>,
    focus: Vec<(ConversationId, bool, bool)>,
    latest: Vec<ConversationId>,
    jumps: Vec<(ConversationId, domain::MessageTs)>,
    profiles: Vec<UserId>,
    retries: Vec<domain::ClientMsgId>,
    discards: Vec<domain::ClientMsgId>,
    failed: bool,
    history_retries: Vec<ConversationId>,
    expired: bool,
    /// What the source reports as its members revision (`None`: not tracked).
    members_rev: Option<u64>,
    /// What the source reports as its shown revision (`None`: not tracked).
    shown_rev: Option<u64>,
    /// Messages that arrived by a live event.
    pub(crate) live: std::collections::HashSet<MessageId>,
}

impl Src {
    pub(crate) fn load(&mut self, ms: Vec<Message>, more: bool) {
        reduce(
            &mut self.state,
            Input::HistoryLoaded {
                conversation: cid("C1"),
                page: HistoryPage {
                    messages: ms,
                    has_more: more,
                    thread_read: None,
                },
            },
        );
    }
}

impl TimelineSource for Src {
    fn window(&self, c: &ConversationId) -> Option<&MessageWindow> {
        self.state.windows.get(c)
    }
    fn member(&self, u: &UserId) -> Option<&Member> {
        self.state.members.get(u)
    }
    fn self_user(&self) -> Option<&UserId> {
        Some(&self.me)
    }
    fn members_rev(&self) -> Option<u64> {
        self.members_rev
    }
    fn shown_rev(&self) -> Option<u64> {
        self.shown_rev
    }
    fn arrived_live(&self, id: &MessageId) -> bool {
        self.live.contains(id)
    }
    fn capabilities(&self) -> &Capabilities {
        &self.caps
    }
    fn load_older(&mut self, c: ConversationId, _cx: &mut App) {
        self.loads.push(c);
    }
    fn history_failed(&self, _: &ConversationId) -> bool {
        self.failed
    }
    fn session_expired(&self) -> bool {
        self.expired
    }
    fn workspace_state(&self) -> Option<&WorkspaceState> {
        Some(&self.state)
    }
    fn retry_history(&mut self, c: ConversationId, _: &mut App) {
        self.history_retries.push(c);
    }
    fn conversation(&self, id: &ConversationId) -> Option<&domain::Conversation> {
        self.state.conversations.get(id)
    }
    fn opened_marker(&self, c: &ConversationId) -> Option<Option<domain::MessageTs>> {
        self.state.opened_marker(c)
    }
    fn popout_marker(&self, c: &ConversationId) -> Option<Option<domain::MessageTs>> {
        self.state.popout_marker(c)
    }
    fn jump(&self) -> Option<&MessageId> {
        self.state.jump.as_ref()
    }
    fn jump_to_latest(&mut self, c: ConversationId, _cx: &mut App) {
        self.latest.push(c);
    }
    fn jump_to_date(&mut self, c: ConversationId, at: domain::MessageTs, _cx: &mut App) {
        self.jumps.push((c, at));
    }
    fn edit(&mut self, id: MessageId, text: String, _cx: &mut App) {
        self.edits.push((id, text));
    }
    fn delete(&mut self, id: MessageId, _cx: &mut App) {
        self.deletes.push(id);
    }
    fn react(&mut self, _: MessageId, _: domain::EmojiRef, _: bool, _: &mut App) {}
    fn mark_unread(&mut self, id: MessageId, _cx: &mut App) {
        self.unreads.push(id);
    }
    fn focus(&mut self, c: ConversationId, at_bottom: bool, window_active: bool, _cx: &mut App) {
        self.focus.push((c, at_bottom, window_active));
    }
    fn custom_emoji(&self) -> Vec<domain::CustomEmoji> {
        Vec::new()
    }
    fn open_profile(&mut self, user: UserId, _cx: &mut App) {
        self.profiles.push(user);
    }
    fn retry_send(&mut self, id: domain::ClientMsgId, _cx: &mut App) {
        self.retries.push(id);
    }
    fn discard_send(&mut self, id: domain::ClientMsgId, _cx: &mut App) {
        self.discards.push(id);
    }
}

pub(crate) fn n_msgs(n: usize) -> Vec<Message> {
    (0..n)
        .map(|i| {
            let mut x = m(&format!("{}.000001", 1_000_000 + i * 600), "u2");
            x.text = Arc::from(format!("message {i}"));
            x
        })
        .collect()
}

fn setup(
    cx: &mut TestAppContext,
    ms: Vec<Message>,
    more: bool,
    caps: Capabilities,
) -> (
    Entity<Src>,
    Entity<Timeline<Src>>,
    &mut gpui::VisualTestContext,
) {
    setup_in(cx, ms, more, caps, None)
}

/// [`setup`] with `C1` being `conversation`.
fn setup_in(
    cx: &mut TestAppContext,
    ms: Vec<Message>,
    more: bool,
    caps: Capabilities,
    conversation: Option<domain::Conversation>,
) -> (
    Entity<Src>,
    Entity<Timeline<Src>>,
    &mut gpui::VisualTestContext,
) {
    setup_with(cx, caps, conversation, move |s| s.load(ms, more))
}

/// [`setup_in`] with `prep` instead of a history page.
pub(crate) fn setup_with(
    cx: &mut TestAppContext,
    caps: Capabilities,
    conversation: Option<domain::Conversation>,
    prep: impl FnOnce(&mut Src),
) -> (
    Entity<Src>,
    Entity<Timeline<Src>>,
    &mut gpui::VisualTestContext,
) {
    cx.update(|cx| {
        themes::init_default(cx);
        components::init(cx);
    });
    let mut state = WorkspaceState::new(WorkspaceKey::new("fake", "w1"), 1000);
    let u = uid("u2");
    state.members.insert(u, member("u2", "Bob"));
    let mut s = Src {
        state,
        me: uid("u1"),
        caps,
        loads: vec![],
        edits: vec![],
        deletes: vec![],
        unreads: vec![],
        focus: vec![],
        latest: vec![],
        jumps: vec![],
        profiles: vec![],
        retries: vec![],
        discards: vec![],
        failed: false,
        history_retries: vec![],
        expired: false,
        members_rev: None,
        shown_rev: None,
        live: Default::default(),
    };
    if let Some(c) = conversation {
        s.state.conversations.insert(c.id.clone(), c);
    }
    prep(&mut s);
    let src = cx.new(|_| s);
    let src2 = src.clone();
    let (view, vcx) =
        cx.add_window_view(move |_w, cx| Timeline::new(src2, cid("C1"), Clock::H24, cx));
    vcx.run_until_parked();
    (src, view, vcx)
}

pub(crate) fn all_caps() -> Capabilities {
    Capabilities {
        edit: true,
        delete: true,
        ..Default::default()
    }
}

/// Scrolls the content down by `dy` (towards older messages) with a wheel event.
pub(crate) fn wheel(vcx: &mut gpui::VisualTestContext, dy: f32) {
    vcx.simulate_event(ScrollEvent {
        position: point(px(50.0), px(50.0)),
        delta: ScrollDelta::Pixels(point(px(0.0), px(dy))),
        source: ScrollSource::Pointer,
        ..Default::default()
    });
}

pub(crate) fn scroll_to_top(vcx: &mut gpui::VisualTestContext) {
    for _ in 0..40 {
        wheel(vcx, 1_000.0);
    }
}

#[gpui::test]
fn only_visible_rows_render(cx: &mut TestAppContext) {
    let (_s, view, vcx) = setup(cx, n_msgs(200), false, all_caps());
    let n = view.read_with(vcx, |v, _| v.rendered_rows());
    assert!(n > 0 && n < 60, "rendered {n}");
}

#[gpui::test]
fn new_message_sticks_to_bottom_only_at_bottom(cx: &mut TestAppContext) {
    let (src, view, vcx) = setup(cx, n_msgs(100), false, all_caps());
    assert!(view.read_with(vcx, |v, _| v.is_at_bottom()));
    let mut more = n_msgs(101);
    more.push(m("9000000.000001", "u2"));
    src.update(vcx, |s, cx| {
        s.load(more.clone(), false);
        cx.notify();
    });
    vcx.run_until_parked();
    assert!(view.read_with(vcx, |v, _| v.is_at_bottom()), "stuck");

    wheel(vcx, 300.0);
    assert!(!view.read_with(vcx, |v, _| v.is_at_bottom()));
    more.push(m("9000100.000001", "u2"));
    src.update(vcx, |s, cx| {
        s.load(more.clone(), false);
        cx.notify();
    });
    vcx.run_until_parked();
    assert!(
        !view.read_with(vcx, |v, _| v.is_at_bottom()),
        "must not jump"
    );
}

#[gpui::test]
fn scroll_to_top_loads_older_once(cx: &mut TestAppContext) {
    let (src, _view, vcx) = setup(cx, n_msgs(100), true, all_caps());
    scroll_to_top(vcx);
    assert_eq!(src.read_with(vcx, |s, _| s.loads.clone()), vec![cid("C1")]);

    // A new page arrives; reaching the top again requests the next page.
    src.update(vcx, |s, cx| {
        let mut older: Vec<Message> = (0..50)
            .map(|i| m(&format!("{}.000001", 500_000 + i * 600), "u2"))
            .collect();
        older.extend(n_msgs(100));
        s.load(older, true);
        cx.notify();
    });
    vcx.run_until_parked();
    scroll_to_top(vcx);
    assert_eq!(src.read_with(vcx, |s, _| s.loads.len()), 2);
}

#[gpui::test]
fn older_request_is_retried_after_a_scroll_when_the_window_did_not_change(cx: &mut TestAppContext) {
    // The fetch ends without changing the window (a failure, an empty page).
    let (src, _view, vcx) = setup(cx, n_msgs(100), true, all_caps());
    scroll_to_top(vcx);
    assert_eq!(src.read_with(vcx, |s, _| s.loads.len()), 1);
    // Staying at the top never asks again by itself.
    vcx.run_until_parked();
    wheel(vcx, 0.0);
    vcx.run_until_parked();
    assert_eq!(src.read_with(vcx, |s, _| s.loads.len()), 1, "no storm");
    // Scrolling away and back to the top retries once.
    wheel(vcx, -600.0);
    wheel(vcx, -600.0);
    vcx.run_until_parked();
    scroll_to_top(vcx);
    assert_eq!(src.read_with(vcx, |s, _| s.loads.len()), 2, "retry");
}

#[gpui::test]
fn no_load_when_no_more_history(cx: &mut TestAppContext) {
    let (src, _view, vcx) = setup(cx, n_msgs(100), false, all_caps());
    scroll_to_top(vcx);
    assert!(src.read_with(vcx, |s, _| s.loads.is_empty()));
}

#[gpui::test]
fn edit_delete_only_on_own_messages(cx: &mut TestAppContext) {
    let mut mine = m("2000000.000001", "u1");
    mine.text = Arc::from("mine");
    let theirs = m("2000100.000001", "u2");
    let mut pending = m("2000200.000001", "u1");
    pending.state = DeliveryState::Pending;
    let (src, view, vcx) = setup(
        cx,
        vec![mine.clone(), theirs.clone(), pending.clone()],
        false,
        all_caps(),
    );
    vcx.update(|w, cx| w.focus(&view.read(cx).focus_handle(cx), cx));
    let events = Arc::new(std::sync::Mutex::new(Vec::new()));
    let ev = events.clone();
    vcx.update(|_, cx| {
        cx.subscribe(&view, move |_, e: &TimelineEvent, _| {
            ev.lock().unwrap().push(e.clone())
        })
        .detach()
    });

    // Not own: nothing happens.
    view.update(vcx, |v, cx| v.select(Some(theirs.id.clone()), cx));
    vcx.dispatch_action(EditMessage);
    vcx.dispatch_action(DeleteMessage);
    assert!(events.lock().unwrap().is_empty());
    assert!(view.read_with(vcx, |v, _| v.pending_delete().is_none()));

    // Own: edit emits a request, delete asks for confirmation first.
    view.update(vcx, |v, cx| v.select(Some(mine.id.clone()), cx));
    vcx.dispatch_action(EditMessage);
    assert_eq!(
        events.lock().unwrap().clone(),
        vec![TimelineEvent::EditRequested {
            id: mine.id.clone(),
            text: "mine".into()
        }]
    );
    vcx.dispatch_action(DeleteMessage);
    assert!(src.read_with(vcx, |s, _| s.deletes.is_empty()));
    assert_eq!(
        view.read_with(vcx, |v, _| v.pending_delete().cloned()),
        Some(mine.id.clone())
    );
    view.update(vcx, |v, cx| v.confirm_delete(cx));
    assert_eq!(
        src.read_with(vcx, |s, _| s.deletes.clone()),
        vec![mine.id.clone()]
    );

    // Pending (unsent) own messages are not editable.
    view.update(vcx, |v, cx| v.select(Some(pending.id.clone()), cx));
    let before = events.lock().unwrap().len();
    vcx.dispatch_action(EditMessage);
    assert_eq!(events.lock().unwrap().len(), before);
}

#[gpui::test]
fn delete_asks_for_a_confirmation_dialog_with_the_message_text(cx: &mut TestAppContext) {
    let mut mine = m("2000000.000001", "u1");
    mine.text = Arc::from("delete me");
    let (src, view, vcx) = setup(cx, vec![mine.clone()], false, all_caps());
    vcx.update(|w, cx| w.focus(&view.read(cx).focus_handle(cx), cx));
    let events = Arc::new(std::sync::Mutex::new(Vec::new()));
    let ev = events.clone();
    vcx.update(|_, cx| {
        cx.subscribe(&view, move |_, e: &TimelineEvent, _| {
            ev.lock().unwrap().push(e.clone())
        })
        .detach()
    });

    view.update(vcx, |v, cx| v.select(Some(mine.id.clone()), cx));
    vcx.dispatch_action(DeleteMessage);
    assert!(src.read_with(vcx, |s, _| s.deletes.is_empty()));
    // The host needs the message text to show the dialog's preview.
    assert_eq!(
        events.lock().unwrap().clone(),
        vec![TimelineEvent::DeleteRequested {
            id: mine.id.clone(),
            text: "delete me".into(),
        }]
    );
    assert_eq!(
        view.read_with(vcx, |v, _| v.pending_delete().cloned()),
        Some(mine.id.clone())
    );

    // Cancelling the dialog leaves the message; confirming runs the delete.
    view.update(vcx, |v, cx| v.cancel_delete(cx));
    assert_eq!(
        src.read_with(vcx, |s, _| s.deletes.clone()),
        Vec::<MessageId>::new()
    );
    vcx.dispatch_action(DeleteMessage);
    view.update(vcx, |v, cx| v.confirm_delete(cx));
    assert_eq!(
        src.read_with(vcx, |s, _| s.deletes.clone()),
        vec![mine.id.clone()]
    );
}

#[gpui::test]
fn a_conversation_change_cancels_the_pending_delete(cx: &mut TestAppContext) {
    let mine = m("2000000.000001", "u1");
    let (_src, view, vcx) = setup(cx, vec![mine.clone()], false, all_caps());
    vcx.update(|w, cx| w.focus(&view.read(cx).focus_handle(cx), cx));
    let events = Arc::new(std::sync::Mutex::new(Vec::new()));
    let ev = events.clone();
    vcx.update(|_, cx| {
        cx.subscribe(&view, move |_, e: &TimelineEvent, _| {
            ev.lock().unwrap().push(e.clone())
        })
        .detach()
    });
    view.update(vcx, |v, cx| v.select(Some(mine.id.clone()), cx));
    vcx.dispatch_action(DeleteMessage);
    view.update(vcx, |v, cx| v.set_conversation(cid("C2"), cx));
    assert_eq!(
        events.lock().unwrap().last().cloned(),
        Some(TimelineEvent::DeleteCancelled)
    );
    assert_eq!(
        view.read_with(vcx, |v, _| v.pending_delete().cloned()),
        None
    );
}

/// Browsing shows one conversation after another in one list. The layout nodes
/// of the rows of those left go with them: GPUI keeps the nodes of rows that
/// scrolled away for a while, and its node storage never shrinks (PAR-208).
#[gpui::test]
fn browsing_conversations_does_not_pile_up_layout_nodes(cx: &mut TestAppContext) {
    let (src, view, vcx) = setup(cx, n_msgs(60), false, all_caps());
    let first = vcx.update(|w, _| w.layout_node_count());
    let mut most = first;
    for c in 2..32 {
        let id = cid(&format!("C{c}"));
        // Every conversation has its own length, so its last rows, those
        // shown, are at other places in the list.
        let messages = (0..60 + c * 40)
            .map(|i| {
                let ts = format!("{}.000001", 1_000_000 + i * 600);
                let mut x = msg(&format!("C{c}"), &ts, "hi");
                x.author = Some(uid("u2"));
                x
            })
            .collect();
        src.update(vcx, |s, cx| {
            reduce(
                &mut s.state,
                Input::HistoryLoaded {
                    conversation: id.clone(),
                    page: HistoryPage {
                        messages,
                        has_more: false,
                        thread_read: None,
                    },
                },
            );
            cx.notify();
        });
        view.update(vcx, |v, cx| v.set_conversation(id, cx));
        vcx.run_until_parked();
        most = most.max(vcx.update(|w, _| w.layout_node_count()));
    }
    assert!(
        most < first * 2,
        "{first} layout nodes for one conversation, {most} at most while browsing"
    );
}

/// Going back to a conversation left a moment ago shows its rows as they were:
/// their layout nodes went with the switch (see the test above), so they are
/// laid out again. The two conversations have rows at the same timestamps with
/// texts of other lengths, so a row of one laid out as the other's shows.
#[gpui::test]
fn going_back_to_a_conversation_shows_its_rows_as_before(cx: &mut TestAppContext) {
    fn messages(conversation: &str, words: impl Fn(usize) -> usize) -> Vec<Message> {
        (0..60)
            .map(|i| {
                let ts = format!("{}.000001", 1_000_000 + i * 600);
                let mut x = msg(conversation, &ts, &"word ".repeat(words(i)));
                x.author = Some(uid("u2"));
                x
            })
            .collect()
    }
    type Rows = Vec<(usize, gpui::Bounds<gpui::Pixels>)>;
    /// The rows in view. A list may also lay out rows above it, and how many
    /// depends on what it measured before.
    fn shown(vcx: &mut gpui::VisualTestContext) -> Rows {
        (0..60)
            .filter_map(|i| {
                let row = format!("timeline-row-{}.000001", 1_000_000 + i * 600);
                Some((i, vcx.debug_bounds(row.leak())?))
            })
            .filter(|(_, b)| b.bottom() > px(0.0))
            .collect()
    }

    let first = messages("C1", |i| 1 + (i % 4) * 120);
    let second = messages("C2", |i| 1 + ((i + 1) % 3) * 200);
    let (src, view, vcx) = setup(cx, first, false, all_caps());
    src.update(vcx, |s, cx| {
        reduce(
            &mut s.state,
            Input::HistoryLoaded {
                conversation: cid("C2"),
                page: HistoryPage {
                    messages: second,
                    has_more: false,
                    thread_read: None,
                },
            },
        );
        cx.notify();
    });
    vcx.run_until_parked();

    let first = shown(vcx);
    let heights: std::collections::HashSet<_> = first
        .iter()
        .map(|(_, b)| f32::from(b.size.height) as i32)
        .collect();
    assert!(heights.len() > 1, "rows of several heights: {first:?}");
    assert_eq!(first.last().unwrap().0, 59, "the newest row is shown");

    view.update(vcx, |v, cx| v.set_conversation(cid("C2"), cx));
    vcx.run_until_parked();
    let second = shown(vcx);
    assert_ne!(first, second, "the conversations have other rows");

    for _ in 0..3 {
        view.update(vcx, |v, cx| v.set_conversation(cid("C1"), cx));
        vcx.run_until_parked();
        assert_eq!(shown(vcx), first, "back in the first conversation");
        view.update(vcx, |v, cx| v.set_conversation(cid("C2"), cx));
        vcx.run_until_parked();
        assert_eq!(shown(vcx), second, "back in the second conversation");
    }
}

#[gpui::test]
fn capabilities_gate_edit_delete(cx: &mut TestAppContext) {
    let mine = m("2000000.000001", "u1");
    let (src, view, vcx) = setup(cx, vec![mine.clone()], false, Capabilities::default());
    vcx.update(|w, cx| w.focus(&view.read(cx).focus_handle(cx), cx));
    view.update(vcx, |v, cx| v.select(Some(mine.id.clone()), cx));
    vcx.dispatch_action(EditMessage);
    vcx.dispatch_action(DeleteMessage);
    assert!(view.read_with(vcx, |v, _| v.pending_delete().is_none()));
    assert!(src.read_with(vcx, |s, _| s.edits.is_empty() && s.deletes.is_empty()));
}

#[gpui::test]
fn mark_unread_action_dispatches(cx: &mut TestAppContext) {
    let (src, view, vcx) = setup(cx, n_msgs(5), false, all_caps());
    let id = MessageId {
        conversation: cid("C1"),
        ts: domain::test_support::ts(&format!("{}.000001", 1_000_000 + 2 * 600)),
    };
    vcx.update(|w, cx| w.focus(&view.read(cx).focus_handle(cx), cx));
    view.update(vcx, |t, cx| t.select(Some(id.clone()), cx));
    vcx.dispatch_action(MarkUnread);
    assert_eq!(src.read_with(vcx, |s, _| s.unreads.clone()), vec![id]);
}

#[gpui::test]
fn focus_reported_on_scroll_to_bottom(cx: &mut TestAppContext) {
    let (src, _view, vcx) = setup(cx, n_msgs(100), false, all_caps());
    vcx.run_until_parked();
    let last =
        |vcx: &mut gpui::VisualTestContext| src.read_with(vcx, |s, _| s.focus.last().cloned());
    let first = last(vcx).expect("reported on open");
    assert_eq!((first.0, first.1), (cid("C1"), true));
    wheel(vcx, 300.0);
    vcx.run_until_parked();
    assert_eq!(last(vcx).map(|f| f.1), Some(false));
    wheel(vcx, -100_000.0);
    vcx.run_until_parked();
    assert_eq!(last(vcx).map(|f| f.1), Some(true));
}

fn id_at(i: usize) -> MessageId {
    MessageId {
        conversation: cid("C1"),
        ts: domain::test_support::ts(&format!("{}.000001", 1_000_000 + i * 600)),
    }
}

#[gpui::test]
fn reveal_selects_a_loaded_message(cx: &mut TestAppContext) {
    let (_src, view, vcx) = setup(cx, n_msgs(100), false, all_caps());
    view.update(vcx, |t, cx| t.reveal(id_at(3), cx));
    vcx.run_until_parked();
    assert_eq!(
        view.read_with(vcx, |t, _| t.selected().cloned()),
        Some(id_at(3))
    );
    assert!(!view.read_with(vcx, |t, _| t.is_at_bottom()));
}

#[gpui::test]
fn reveal_loads_older_pages_until_the_message_arrives(cx: &mut TestAppContext) {
    let (src, view, vcx) = setup(cx, n_msgs(10)[5..].to_vec(), true, all_caps());
    view.update(vcx, |t, cx| t.reveal(id_at(2), cx));
    vcx.run_until_parked();
    assert!(src.read_with(vcx, |s, _| !s.loads.is_empty()));
    assert_eq!(view.read_with(vcx, |t, _| t.selected().cloned()), None);
    src.update(vcx, |s, cx| {
        s.load(n_msgs(10), false);
        cx.notify();
    });
    vcx.run_until_parked();
    assert_eq!(
        view.read_with(vcx, |t, _| t.selected().cloned()),
        Some(id_at(2))
    );
}

#[gpui::test]
fn reveal_gives_up_when_history_is_exhausted(cx: &mut TestAppContext) {
    let (_src, view, vcx) = setup(cx, n_msgs(5), false, all_caps());
    view.update(vcx, |t, cx| t.reveal(id_at(50), cx));
    vcx.run_until_parked();
    assert_eq!(view.read_with(vcx, |t, _| t.selected().cloned()), None);
}

#[gpui::test]
fn an_empty_loaded_conversation_says_so(cx: &mut TestAppContext) {
    let (_s, _view, vcx) = setup(cx, vec![], false, all_caps());
    let b = vcx.debug_bounds("timeline-empty").unwrap();
    let list = vcx.debug_bounds("timeline-list").unwrap();
    assert!(
        b.size.height > gpui::px(50.0) && b.origin.y < list.bottom(),
        "{b:?}"
    );
}

#[gpui::test]
fn a_conversation_still_loading_shows_no_empty_message(cx: &mut TestAppContext) {
    let (src, _view, vcx) = setup(cx, n_msgs(1), false, all_caps());
    // A fresh conversation: opened, no page yet.
    src.update(vcx, |s, cx| {
        s.state.windows.clear();
        cx.notify();
    });
    vcx.run_until_parked();
    assert!(vcx.debug_bounds("timeline-empty").is_none());
    // The pane shows a skeleton meanwhile, not a blank: rows with an image
    // block in the newest, and the loading ring by the label (board States).
    assert!(vcx.debug_bounds("timeline-loading").is_some());
    assert!(vcx.debug_bounds("skeleton-image").is_some());
    assert!(vcx.debug_bounds("loading-ring").is_some());
    assert!(vcx.debug_bounds("timeline-load-error").is_none());
}

fn unload(src: &Entity<Src>, vcx: &mut gpui::VisualTestContext, failed: bool) {
    src.update(vcx, |s, cx| {
        s.state.windows.clear();
        s.failed = failed;
        cx.notify();
    });
    vcx.run_until_parked();
}

#[gpui::test]
fn a_loaded_conversation_shows_neither_skeleton_nor_error(cx: &mut TestAppContext) {
    let (_s, _view, vcx) = setup(cx, n_msgs(3), false, all_caps());
    assert!(vcx.debug_bounds("timeline-loading").is_none());
    assert!(vcx.debug_bounds("timeline-load-error").is_none());
}

#[gpui::test]
fn a_failed_first_page_shows_an_error_with_retry(cx: &mut TestAppContext) {
    let (src, _view, vcx) = setup(cx, n_msgs(1), false, all_caps());
    unload(&src, vcx, true);
    assert!(vcx.debug_bounds("timeline-load-error").is_some());
    assert!(vcx.debug_bounds("timeline-loading").is_none());
    let b = vcx.debug_bounds("timeline-retry").expect("retry button");
    vcx.simulate_click(b.center(), gpui::Modifiers::none());
    assert_eq!(
        src.read_with(vcx, |s, _| s.history_retries.clone()),
        vec![cid("C1")]
    );
}

#[gpui::test]
fn retry_is_reachable_and_activated_from_the_keyboard(cx: &mut TestAppContext) {
    let (src, _view, vcx) = setup(cx, n_msgs(1), false, all_caps());
    unload(&src, vcx, true);
    vcx.update(|w, cx| w.focus_next(cx));
    vcx.simulate_keystrokes("enter");
    assert_eq!(src.read_with(vcx, |s, _| s.history_retries.len()), 1);
}

#[gpui::test]
fn a_conversation_with_messages_shows_no_empty_message(cx: &mut TestAppContext) {
    let (_s, _view, vcx) = setup(cx, n_msgs(3), false, all_caps());
    assert!(vcx.debug_bounds("timeline-empty").is_none());
}

/// Detaches the window from the live end around `target`, as a jump does.
fn detach(src: &mut Src, around: Vec<Message>, target: &Message) {
    reduce(
        &mut src.state,
        Input::AroundLoaded {
            target: target.id.clone(),
            page: domain::AroundPage {
                messages: around,
                has_more_before: true,
                has_more_after: true,
            },
        },
    );
}

#[gpui::test]
fn detached_timeline_shows_jump_to_latest(cx: &mut TestAppContext) {
    let (src, view, vcx) = setup(cx, n_msgs(100), true, all_caps());
    assert!(!view.read_with(vcx, |v, cx| v.is_detached(cx)));
    assert!(vcx.debug_bounds("timeline-jump-to-latest").is_none());
    let all = n_msgs(100);
    let target = all[40].clone();
    src.update(vcx, |s, cx| {
        detach(s, all[30..60].to_vec(), &target);
        cx.notify();
    });
    vcx.run_until_parked();
    assert!(view.read_with(vcx, |v, cx| v.is_detached(cx)));
    assert!(vcx.debug_bounds("timeline-jump-to-latest").is_some());
    view.update(vcx, |v, cx| v.jump_to_latest(cx));
    assert_eq!(src.read_with(vcx, |s, _| s.latest.clone()), [cid("C1")]);
}

#[gpui::test]
fn jump_target_is_selected_and_highlighted_once(cx: &mut TestAppContext) {
    let (src, view, vcx) = setup(cx, n_msgs(100), true, all_caps());
    let all = n_msgs(100);
    let target = all[40].clone();
    src.update(vcx, |s, cx| {
        detach(s, all[30..60].to_vec(), &target);
        cx.notify();
    });
    vcx.run_until_parked();
    assert_eq!(
        view.read_with(vcx, |v, _| v.highlighted().cloned()),
        Some(target.id.clone())
    );
    assert_eq!(
        view.read_with(vcx, |v, _| v.selected().cloned()),
        Some(target.id.clone())
    );
    // The highlight fades by itself.
    vcx.executor()
        .advance_clock(components::timeline::HIGHLIGHT + std::time::Duration::from_millis(50));
    vcx.run_until_parked();
    assert!(view.read_with(vcx, |v, _| v.highlighted().is_none()));
    // The same jump is not shown again.
    src.update(vcx, |_, cx| cx.notify());
    vcx.run_until_parked();
    assert!(view.read_with(vcx, |v, _| v.highlighted().is_none()));
}

#[gpui::test]
fn author_click_opens_profile(cx: &mut TestAppContext) {
    let (src, _view, vcx) = setup(cx, n_msgs(3), false, all_caps());
    let b = vcx.debug_bounds("message-author-1000000.000001");
    assert!(b.is_some(), "the author name of the first row is a target");
    vcx.simulate_click(b.unwrap().center(), gpui::Modifiers::none());
    assert_eq!(src.read_with(vcx, |s, _| s.profiles.clone()), [uid("u2")]);
}

fn every_capability() -> Capabilities {
    Capabilities {
        threads: true,
        edit: true,
        delete: true,
        pins: true,
        saved: true,
        ..Default::default()
    }
}

/// Binds the default keymap's Timeline keys, as the app does at start.
fn bind_timeline_keys(vcx: &mut gpui::VisualTestContext) {
    let text = include_str!("../../../../assets/keymaps/default-macos.json");
    let blocks = settings::parse_keymap(std::path::Path::new("k"), text).unwrap();
    let (bindings, _) = settings::resolve_bindings(&blocks, &[], &|_| true);
    vcx.update(|_, cx| {
        let mut keys = Vec::new();
        for b in bindings {
            let Ok(action) = cx.build_action(&b.action, None) else {
                continue;
            };
            let pred = b
                .context
                .as_deref()
                .and_then(|c| gpui::KeyBindingContextPredicate::parse(c).ok())
                .map(std::rc::Rc::new);
            if let Ok(k) = gpui::KeyBinding::load(&b.keystrokes, action, pred, false, None, cx) {
                keys.push(k);
            }
        }
        cx.bind_keys(keys);
    });
    vcx.run_until_parked();
}

/// Whether the hover bar's ground is painted in full.
fn hover_bar_painted(vcx: &mut gpui::VisualTestContext) -> bool {
    let b = vcx
        .debug_bounds("message-hover-bar-2000000.000001")
        .expect("the bar is laid out");
    vcx.update(|w, cx| {
        let scale = w.scale_factor();
        use themes::ActiveTheme as _;
        let full = gpui::Background::from(cx.theme().colors().elevated_surface_background);
        w.painted_quads().iter().any(|q| {
            (q.bounds.origin.x.0 - f32::from(b.origin.x) * scale).abs() < 1.0
                && (q.bounds.origin.y.0 - f32::from(b.origin.y) * scale).abs() < 1.0
                && q.background == full
        })
    })
}

fn hover_first_row(cx: &mut TestAppContext) -> &mut gpui::VisualTestContext {
    let mine = m("2000000.000001", "u1");
    let (_src, _view, vcx) = setup(cx, vec![mine], false, every_capability());
    let row = vcx
        .debug_bounds("timeline-row-2000000.000001")
        .expect("the row");
    vcx.simulate_mouse_move(row.center(), None, gpui::Modifiers::none());
    vcx.run_until_parked();
    vcx.update(|w, cx| w.draw(cx).clear(cx));
    vcx
}

fn pass(vcx: &mut gpui::VisualTestContext, by: std::time::Duration) {
    vcx.executor().advance_clock(by);
    vcx.run_until_parked();
    vcx.update(|w, cx| {
        w.refresh();
        w.draw(cx).clear(cx);
    });
}

#[gpui::test]
fn the_hover_bar_fades_in_once_the_pointer_settles(cx: &mut TestAppContext) {
    let vcx = hover_first_row(cx);
    assert!(
        vcx.debug_bounds("message-hover-bar-2000000.000001")
            .is_none(),
        "not before the pointer settles"
    );
    assert_eq!(
        vcx.update(|w, cx| w.simulate_next_frame(cx)),
        0,
        "the delay draws no frames"
    );
    pass(vcx, themes::metrics::DURATION_FAST);
    pass(vcx, themes::metrics::DURATION_FAST * 2);
    assert!(hover_bar_painted(vcx));
    crate::common::assert_no_frames(vcx);
}

#[gpui::test]
fn the_hover_bar_shows_at_once_under_reduce_motion(cx: &mut TestAppContext) {
    cx.update(|cx| cx.set_reduce_motion(true));
    let vcx = hover_first_row(cx);
    assert!(hover_bar_painted(vcx));
    crate::common::assert_no_frames(vcx);
}

#[gpui::test]
fn the_hover_bar_shows_at_once_when_frozen(cx: &mut TestAppContext) {
    cx.update(|cx| components::set_motion(cx, components::Motion::Frozen));
    let vcx = hover_first_row(cx);
    assert!(hover_bar_painted(vcx));
    crate::common::assert_no_frames(vcx);
}

/// The floating bar on the pointer's row: React, Reply in thread, Save for
/// later and More. More opens the actions menu, and the bar stays there.
#[gpui::test]
fn hovering_a_row_shows_the_toolbar_and_more_opens_the_menu(cx: &mut TestAppContext) {
    let mine = m("2000000.000001", "u1");
    let (_src, _view, vcx) = setup(cx, vec![mine], false, every_capability());
    let row = vcx
        .debug_bounds("timeline-row-2000000.000001")
        .expect("the row");
    assert!(
        vcx.debug_bounds("message-hover-bar-2000000.000001")
            .is_none(),
        "no bar until the row is hovered"
    );
    vcx.simulate_mouse_move(row.center(), None, gpui::Modifiers::none());
    common::rest(vcx);
    assert!(
        vcx.debug_bounds("message-hover-bar-2000000.000001")
            .is_some()
    );
    for sel in [
        "message-hover-ReplyInThread",
        "message-hover-AddReaction",
        "message-hover-Save",
        "message-more",
    ] {
        assert!(vcx.debug_bounds(sel).is_some(), "{sel} is in the bar");
    }
    let more = vcx.debug_bounds("message-more").unwrap();
    vcx.simulate_click(more.center(), gpui::Modifiers::none());
    vcx.run_until_parked();
    assert!(vcx.debug_bounds("message-actions").is_some());
    // The row keeps its bar while the menu is open, so the pointer can travel.
    assert!(
        vcx.debug_bounds("message-hover-bar-2000000.000001")
            .is_some()
    );
    for sel in [
        "message-action-ReplyInThread",
        "message-action-AddReaction",
        "message-action-Save",
        "message-action-MarkUnread",
        "message-action-Pin",
        "message-action-OpenInNewWindow",
        "message-action-Edit",
        "message-action-Delete",
    ] {
        assert!(vcx.debug_bounds(sel).is_some(), "{sel} is in the menu");
    }
}

/// More while its menu is open closes the menu; the next press opens it
/// again. The first of several rows in a tall window, so the menu hangs
/// below the bar and More stays pressable.
#[gpui::test]
fn more_toggles_the_actions_menu(cx: &mut TestAppContext) {
    let ts: Vec<&'static str> = (10..40)
        .map(|i| &*format!("20000{i}.000001").leak())
        .collect();
    let ms = ts.iter().map(|t| m(t, "u1")).collect();
    let (_src, _view, vcx) = setup(cx, ms, false, every_capability());
    vcx.simulate_resize(gpui::size(px(900.), px(1400.)));
    vcx.update(|w, cx| w.draw(cx).clear(cx));
    // A row with room for the menu under it.
    let row = ts
        .iter()
        .filter_map(|t| vcx.debug_bounds(format!("timeline-row-{t}").leak()))
        .find(|b| b.top() < px(800.))
        .expect("a row high in the window");
    vcx.simulate_mouse_move(row.center(), None, gpui::Modifiers::none());
    common::rest(vcx);
    let more = vcx.debug_bounds("message-more").expect("More is drawn");
    for open in [true, false, true] {
        vcx.simulate_click(more.center(), gpui::Modifiers::none());
        vcx.run_until_parked();
        vcx.update(|w, cx| w.draw(cx).clear(cx));
        assert_eq!(
            vcx.debug_bounds("message-actions").is_some(),
            open,
            "More leaves the menu open: {open}"
        );
        if let Some(menu) = vcx.debug_bounds("message-actions") {
            assert!(
                !menu.contains(&more.center()),
                "the press lands on More, not on the menu"
            );
        }
    }
}

/// Sweeping down ten rows without resting on one draws no bar and asks for no
/// animation frame; nor does a row the pointer left during its delay.
#[gpui::test]
fn sweeping_over_rows_asks_for_no_frame(cx: &mut TestAppContext) {
    let (_src, _view, vcx) = setup(cx, n_msgs(40), false, every_capability());
    vcx.simulate_resize(gpui::size(px(900.), px(1400.)));
    common::rest(vcx);
    let hover = vcx.update(|_, cx| {
        use themes::ActiveTheme as _;
        cx.theme().colors().element_hover
    });
    let rows: Vec<_> = (0..40)
        .filter_map(|i| {
            let ts = format!("{}.000001", 1_000_000 + i * 600);
            let row = vcx.debug_bounds(format!("timeline-row-{ts}").leak())?;
            (row.top() >= px(0.) && row.bottom() <= px(1400.)).then_some((ts, row))
        })
        .take(10)
        .collect();
    assert_eq!(rows.len(), 10);
    // Drains what setup and the resize still had queued.
    vcx.update(|w, cx| w.simulate_next_frame(cx));
    vcx.run_until_parked();
    vcx.update(|w, cx| w.draw(cx).clear(cx));
    common::assert_no_frames(vcx);
    for (ts, row) in &rows {
        vcx.simulate_mouse_move(row.center(), None, gpui::Modifiers::none());
        vcx.run_until_parked();
        vcx.update(|w, cx| w.draw(cx).clear(cx));
        assert_eq!(vcx.update(|w, cx| w.simulate_next_frame(cx)), 0, "{ts}");
        assert!(
            common::painted_under(vcx, row.center(), hover),
            "the pointer is on row {ts}"
        );
        vcx.executor()
            .advance_clock(themes::metrics::DURATION_FAST / 4);
        vcx.run_until_parked();
        vcx.update(|w, cx| w.draw(cx).clear(cx));
        assert_eq!(vcx.update(|w, cx| w.simulate_next_frame(cx)), 0, "{ts}");
        assert!(
            vcx.debug_bounds(format!("message-hover-bar-{ts}").leak())
                .is_none(),
            "no bar during the delay"
        );
    }
    vcx.simulate_mouse_move(point(px(0.), px(0.)), None, gpui::Modifiers::none());
    common::rest(vcx);
    for (ts, _) in &rows {
        assert!(
            vcx.debug_bounds(format!("message-hover-bar-{ts}").leak())
                .is_none(),
            "the delay ended with the pointer"
        );
    }
    crate::common::assert_no_frames(vcx);
}

/// Opens the More menu of the settled bar, closes it with `close` while the
/// pointer is on the row, and checks the next frame. The row is the first of
/// several in a tall window, so the menu hangs below More: over it, closing
/// would fade More's own hover tint in.
fn closing_the_menu_keeps_the_bar(
    cx: &mut TestAppContext,
    close: impl FnOnce(&Entity<Timeline<Src>>, &mut gpui::VisualTestContext, gpui::Point<gpui::Pixels>),
) {
    let ms = (0..30)
        .map(|i| m(format!("{}.000001", 2_000_000 + i).leak(), "u1"))
        .collect();
    let (_src, view, vcx) = setup(cx, ms, false, every_capability());
    vcx.simulate_resize(gpui::size(px(900.), px(1400.)));
    vcx.update(|w, cx| w.draw(cx).clear(cx));
    let row = vcx
        .debug_bounds("timeline-row-2000000.000001")
        .expect("the row");
    vcx.simulate_mouse_move(row.center(), None, gpui::Modifiers::none());
    common::rest(vcx);
    let more = vcx.debug_bounds("message-more").expect("More is drawn");
    vcx.simulate_mouse_move(more.center(), None, gpui::Modifiers::none());
    vcx.simulate_click(more.center(), gpui::Modifiers::none());
    common::rest(vcx);
    let menu = vcx.debug_bounds("message-actions").expect("menu open");
    assert!(!menu.contains(&more.center()), "the menu is clear of More");
    close(&view, vcx, more.center());
    vcx.run_until_parked();
    vcx.update(|w, cx| {
        w.refresh();
        w.draw(cx).clear(cx);
    });
    assert!(vcx.debug_bounds("message-actions").is_none(), "menu closed");
    assert!(hover_bar_painted(vcx), "the bar stays in full");
    crate::common::assert_no_frames(vcx);
}

#[gpui::test]
fn escape_on_the_menu_keeps_the_hover_bar(cx: &mut TestAppContext) {
    closing_the_menu_keeps_the_bar(cx, |view, vcx, _| {
        vcx.update(|w, cx| w.focus(&view.read(cx).focus_handle(cx), cx));
        vcx.simulate_keystrokes("escape")
    });
}

#[gpui::test]
fn a_second_click_on_more_keeps_the_hover_bar(cx: &mut TestAppContext) {
    closing_the_menu_keeps_the_bar(cx, |_, vcx, more| {
        vcx.simulate_click(more, gpui::Modifiers::none())
    });
}

#[gpui::test]
fn choosing_an_action_keeps_the_hover_bar(cx: &mut TestAppContext) {
    // Save's success mark has its own pop; this test checks the menu's row.
    cx.update(|cx| cx.set_reduce_motion(true));
    closing_the_menu_keeps_the_bar(cx, |view, vcx, _| {
        view.update_in(vcx, |t, w, cx| {
            let id = t.menu_open_for().expect("the menu's message").clone();
            t.run_action(components::MessageAction::Save, id, w, cx);
        })
    });
}

/// Neither the hover bar of message `ts` nor the hover tint at `at` is drawn.
fn assert_not_hovered(vcx: &mut gpui::VisualTestContext, ts: &str, at: gpui::Point<gpui::Pixels>) {
    vcx.run_until_parked();
    vcx.update(|w, cx| {
        w.refresh();
        w.draw(cx).clear(cx);
    });
    assert!(vcx.debug_bounds("message-actions").is_none(), "menu closed");
    assert!(
        vcx.debug_bounds(format!("message-hover-bar-{ts}").leak())
            .is_none(),
        "no bar"
    );
    let hover = vcx.update(|_, cx| {
        use themes::ActiveTheme as _;
        cx.theme().colors().element_hover
    });
    assert!(!common::painted_under(vcx, at, hover), "no hover tint");
    common::assert_no_frames(vcx);
}

/// The pointer left the window from beside the menu's row, so it is on no
/// message when Escape closes the menu.
#[gpui::test]
fn closing_the_menu_with_the_pointer_outside_leaves_no_bar(cx: &mut TestAppContext) {
    let ms = (0..30)
        .map(|i| m(format!("{}.000001", 2_000_000 + i).leak(), "u1"))
        .collect();
    let (_src, view, vcx) = setup(cx, ms, false, every_capability());
    vcx.simulate_resize(gpui::size(px(900.), px(1400.)));
    vcx.update(|w, cx| w.draw(cx).clear(cx));
    let row = vcx
        .debug_bounds("timeline-row-2000000.000001")
        .expect("the row");
    vcx.simulate_mouse_move(row.center(), None, gpui::Modifiers::none());
    common::rest(vcx);
    let more = vcx.debug_bounds("message-more").expect("More is drawn");
    vcx.simulate_mouse_move(more.center(), None, gpui::Modifiers::none());
    vcx.simulate_click(more.center(), gpui::Modifiers::none());
    common::rest(vcx);
    assert!(vcx.debug_bounds("message-actions").is_some(), "menu open");
    let edge = point(row.left() + px(1.), row.center().y);
    vcx.simulate_mouse_move(edge, None, gpui::Modifiers::none());
    vcx.simulate_event(gpui::MouseExitEvent {
        position: edge,
        pressed_button: None,
        modifiers: gpui::Modifiers::none(),
    });
    vcx.update(|w, cx| w.focus(&view.read(cx).focus_handle(cx), cx));
    vcx.simulate_keystrokes("escape");
    assert_not_hovered(vcx, "2000000.000001", row.center());
}

/// A timeline with a composer's worth of window under it.
struct AboveComposer(Entity<Timeline<Src>>);

impl gpui::Render for AboveComposer {
    fn render(
        &mut self,
        _: &mut gpui::Window,
        _: &mut gpui::Context<Self>,
    ) -> impl gpui::IntoElement {
        use gpui::{InteractiveElement as _, ParentElement as _, Styled as _};
        gpui::div()
            .size_full()
            .flex()
            .flex_col()
            .child(gpui::div().w_full().h(px(600.)).child(self.0.clone()))
            .child(gpui::div().w_full().h(px(300.)).occlude())
    }
}

/// A tall message runs on under the composer: a click there closes its menu
/// with the pointer on the composer, not on the message.
#[gpui::test]
fn closing_the_menu_over_the_composer_leaves_no_bar(cx: &mut TestAppContext) {
    let mut ms = n_msgs(20);
    ms[0].text = Arc::from("line\n".repeat(60));
    let (src, _, _) = setup(cx, ms, false, every_capability());
    let (_host, vcx) = cx.add_window_view(move |_w, cx| {
        AboveComposer(cx.new(|cx| Timeline::new(src, cid("C1"), Clock::H24, cx)))
    });
    vcx.simulate_resize(gpui::size(px(900.), px(900.)));
    vcx.run_until_parked();
    scroll_to_top(vcx);
    common::rest(vcx);
    let row = vcx
        .debug_bounds("timeline-row-1000000.000001")
        .expect("the tall row");
    assert!(
        row.top() < px(500.) && row.bottom() > px(800.),
        "the row runs under the composer: {row:?}"
    );
    let on_row = point(row.center().x, row.top().max(px(0.)) + px(40.));
    right_click(vcx, on_row);
    common::rest(vcx);
    let menu = vcx.debug_bounds("message-actions").expect("menu open");
    let on_composer = point(row.left() + px(2.), px(780.));
    assert!(
        !menu.contains(&on_composer),
        "the menu is clear of the click"
    );
    vcx.simulate_mouse_move(on_composer, None, gpui::Modifiers::none());
    vcx.simulate_click(on_composer, gpui::Modifiers::none());
    assert_not_hovered(vcx, "1000000.000001", on_row);
}

/// A timeline under a host that covers the window for Forward, as the app's
/// dialog does.
struct WithDialog {
    timeline: Entity<Timeline<Src>>,
    open: bool,
}

impl gpui::Render for WithDialog {
    fn render(
        &mut self,
        _: &mut gpui::Window,
        _: &mut gpui::Context<Self>,
    ) -> impl gpui::IntoElement {
        use gpui::prelude::FluentBuilder as _;
        use gpui::{InteractiveElement as _, ParentElement as _, Styled as _};
        gpui::div()
            .size_full()
            .relative()
            .child(self.timeline.clone())
            .when(self.open, |d| {
                d.child(
                    gpui::div()
                        .absolute()
                        .top_0()
                        .left_0()
                        .size_full()
                        .occlude(),
                )
            })
    }
}

/// A menu item over its own message opens a dialog: the message under its
/// scrim is not hovered, nor after the dialog closes with the pointer away.
#[gpui::test]
fn an_action_opening_a_layer_leaves_no_bar(cx: &mut TestAppContext) {
    let mut ms = n_msgs(20);
    ms[0].text = Arc::from("line\n".repeat(60));
    let caps = Capabilities {
        forward: true,
        ..every_capability()
    };
    let (src, _, _) = setup(cx, ms, false, caps);
    let (host, vcx) = cx.add_window_view(move |_w, cx| {
        let timeline = cx.new(|cx| Timeline::new(src, cid("C1"), Clock::H24, cx));
        cx.subscribe(
            &timeline,
            |this: &mut WithDialog, _, e: &TimelineEvent, cx| {
                if matches!(e, TimelineEvent::ForwardRequested { .. }) {
                    this.open = true;
                    cx.notify();
                }
            },
        )
        .detach();
        WithDialog {
            timeline,
            open: false,
        }
    });
    let view = host.read_with(vcx, |h, _| h.timeline.clone());
    vcx.simulate_resize(gpui::size(px(900.), px(900.)));
    vcx.run_until_parked();
    scroll_to_top(vcx);
    common::rest(vcx);
    let row = vcx
        .debug_bounds("timeline-row-1000000.000001")
        .expect("the tall row");
    right_click(vcx, point(row.center().x, row.top().max(px(0.)) + px(40.)));
    common::rest(vcx);
    let item = vcx
        .debug_bounds("message-action-Forward")
        .expect("Forward is offered")
        .center();
    assert!(row.contains(&item), "the item lies over its own message");
    vcx.simulate_mouse_move(item, None, gpui::Modifiers::none());
    vcx.simulate_click(item, gpui::Modifiers::none());
    assert!(host.read_with(vcx, |h, _| h.open), "the dialog is open");
    assert_not_hovered(vcx, "1000000.000001", item);

    // The pointer goes elsewhere and Escape closes the dialog.
    vcx.simulate_mouse_move(point(px(2.), px(2.)), None, gpui::Modifiers::none());
    host.update(vcx, |h, cx| {
        h.open = false;
        cx.notify();
    });
    vcx.update(|w, cx| w.focus(&view.read(cx).focus_handle(cx), cx));
    vcx.simulate_keystrokes("escape");
    assert_not_hovered(vcx, "1000000.000001", item);
}

/// The menu's row is scrolled away, the pointer comes onto another message and
/// Escape closes the menu: that message keeps the hover.
#[gpui::test]
fn closing_the_menu_of_a_row_scrolled_away_keeps_the_pointed_one(cx: &mut TestAppContext) {
    let (_src, view, vcx) = setup(cx, n_msgs(100), false, every_capability());
    vcx.simulate_resize(gpui::size(px(900.), px(900.)));
    vcx.run_until_parked();
    scroll_to_top(vcx);
    common::rest(vcx);
    let row = vcx
        .debug_bounds("timeline-row-1000000.000001")
        .expect("the first row");
    let at = point(row.left() + px(40.), row.center().y);
    right_click(vcx, at);
    common::rest(vcx);
    assert!(vcx.debug_bounds("message-actions").is_some(), "menu open");
    vcx.simulate_event(ScrollEvent {
        position: point(px(5.), px(880.)),
        delta: ScrollDelta::Pixels(point(px(0.), px(-1500.))),
        source: ScrollSource::Pointer,
        ..Default::default()
    });
    common::rest(vcx);
    let other = (1..100)
        .map(|i| format!("{}.000001", 1_000_000 + i * 600))
        .find(|ts| {
            vcx.debug_bounds(format!("timeline-row-{ts}").leak())
                .is_some_and(|r| r.contains(&at))
        })
        .expect("another message under the pointer");
    vcx.simulate_mouse_move(at + point(px(1.), px(0.)), None, gpui::Modifiers::none());
    common::rest(vcx);
    let other_bar: &'static str = format!("message-hover-bar-{other}").leak();
    assert!(vcx.debug_bounds(other_bar).is_some(), "its bar is drawn");
    vcx.update(|w, cx| w.focus(&view.read(cx).focus_handle(cx), cx));
    vcx.simulate_keystrokes("escape");
    common::rest(vcx);
    assert!(vcx.debug_bounds("message-actions").is_none(), "menu closed");
    assert!(vcx.debug_bounds(other_bar).is_some(), "its bar stays");
}

/// The pointer rests on one message while the keyboard opens and closes the
/// menu of another: the pointed one gets its hover back.
#[gpui::test]
fn closing_a_keyboard_menu_hovers_the_pointed_message(cx: &mut TestAppContext) {
    let ms: Vec<_> = (0..30)
        .map(|i| m(format!("{}.000001", 2_000_000 + i).leak(), "u1"))
        .collect();
    let selected = ms[0].id.clone();
    let (_src, view, vcx) = setup(cx, ms, false, every_capability());
    vcx.simulate_resize(gpui::size(px(900.), px(1400.)));
    vcx.update(|w, cx| w.draw(cx).clear(cx));
    let row = vcx
        .debug_bounds("timeline-row-2000020.000001")
        .expect("the pointed row");
    let at = point(row.left() + px(40.), row.center().y);
    vcx.simulate_mouse_move(at, None, gpui::Modifiers::none());
    common::rest(vcx);
    vcx.update(|w, cx| w.focus(&view.read(cx).focus_handle(cx), cx));
    view.update(vcx, |v, cx| v.select(Some(selected), cx));
    vcx.run_until_parked();
    vcx.dispatch_action(components::OpenActions);
    common::rest(vcx);
    let menu = vcx.debug_bounds("message-actions").expect("menu open");
    assert!(!menu.contains(&at), "the menu is clear of the pointer");
    vcx.simulate_keystrokes("escape");
    common::rest(vcx);
    assert!(vcx.debug_bounds("message-actions").is_none(), "menu closed");
    assert!(
        vcx.debug_bounds("message-hover-bar-2000020.000001")
            .is_some(),
        "the pointed message has its bar"
    );
    let hover = vcx.update(|_, cx| {
        use themes::ActiveTheme as _;
        cx.theme().colors().element_hover
    });
    assert!(common::painted_under(vcx, at, hover), "and its hover tint");
    assert!(
        vcx.debug_bounds("message-hover-bar-2000000.000001")
            .is_none(),
        "the menu's row lost its bar"
    );
    common::assert_no_frames(vcx);
}

/// The pointed message is a send the server confirms under the pointer, which
/// changes its id: it still gets its hover back after a keyboard menu.
#[gpui::test]
fn closing_a_keyboard_menu_hovers_a_message_confirmed_under_the_pointer(cx: &mut TestAppContext) {
    let sent = |ts: &str, state: DeliveryState| {
        let mut x = m(ts, "u1");
        x.client_msg_id = Some(domain::test_support::cmid("k1"));
        x.state = state;
        x
    };
    let mut ms: Vec<_> = (0..30)
        .map(|i| m(format!("{}.000001", 2_000_000 + i).leak(), "u1"))
        .collect();
    ms[29] = sent("2000029.000001", DeliveryState::Pending);
    let selected = ms[0].id.clone();
    let (src, view, vcx) = setup(cx, ms.clone(), false, every_capability());
    vcx.simulate_resize(gpui::size(px(900.), px(1400.)));
    vcx.update(|w, cx| w.draw(cx).clear(cx));
    let row = vcx
        .debug_bounds("timeline-row-2000029.000001")
        .expect("the pending row");
    let at = point(row.left() + px(40.), row.center().y);
    vcx.simulate_mouse_move(at, None, gpui::Modifiers::none());
    common::rest(vcx);
    ms[29] = sent("2000029.000002", DeliveryState::Delivered);
    src.update(vcx, |s, cx| {
        s.load(ms, false);
        cx.notify();
    });
    common::rest(vcx);
    assert!(
        vcx.debug_bounds("timeline-row-2000029.000002")
            .is_some_and(|r| r.contains(&at)),
        "the confirmed row is still under the pointer"
    );
    vcx.update(|w, cx| w.focus(&view.read(cx).focus_handle(cx), cx));
    view.update(vcx, |v, cx| v.select(Some(selected), cx));
    vcx.run_until_parked();
    vcx.dispatch_action(components::OpenActions);
    common::rest(vcx);
    let menu = vcx.debug_bounds("message-actions").expect("menu open");
    assert!(!menu.contains(&at), "the menu is clear of the pointer");
    vcx.simulate_keystrokes("escape");
    common::rest(vcx);
    assert!(vcx.debug_bounds("message-actions").is_none(), "menu closed");
    assert!(
        vcx.debug_bounds("message-hover-bar-2000029.000002")
            .is_some(),
        "the confirmed message has its bar"
    );
    let hover = vcx.update(|_, cx| {
        use themes::ActiveTheme as _;
        cx.theme().colors().element_hover
    });
    assert!(common::painted_under(vcx, at, hover), "and its hover tint");
    common::assert_no_frames(vcx);
}

fn right_click(vcx: &mut gpui::VisualTestContext, at: gpui::Point<gpui::Pixels>) {
    vcx.simulate_mouse_move(at, None, gpui::Modifiers::none());
    vcx.simulate_mouse_down(at, gpui::MouseButton::Right, gpui::Modifiers::none());
    vcx.simulate_mouse_up(at, gpui::MouseButton::Right, gpui::Modifiers::none());
    vcx.run_until_parked();
    vcx.update(|w, cx| w.draw(cx).clear(cx));
}

/// A right click opens the menu at the pointer, not at a fixed place in the
/// row; near the window's bottom right it is pushed back inside; a menu
/// opened by the keyboard afterwards does not reuse the old point.
#[gpui::test]
fn a_right_click_opens_the_menu_at_the_pointer(cx: &mut TestAppContext) {
    let (_src, view, vcx) = setup(cx, n_msgs(40), false, all_caps());
    let window = gpui::size(px(900.), px(900.));
    vcx.simulate_resize(window);
    vcx.update(|w, cx| w.draw(cx).clear(cx));
    let rows: Vec<_> = (0..40)
        .filter_map(|i| {
            let sel = format!("timeline-row-{}.000001", 1_000_000 + i * 600);
            vcx.debug_bounds(sel.leak())
        })
        .filter(|b| b.top() >= px(0.) && b.bottom() <= window.height)
        .collect();
    let high = rows
        .iter()
        .find(|b| b.top() > px(40.) && b.top() < px(250.))
        .expect("a row high in the window");
    let at = gpui::point(high.left() + px(137.), high.center().y);
    right_click(vcx, at);
    let menu = vcx.debug_bounds("message-actions").expect("the menu");
    assert!(
        (menu.origin.x - at.x).abs() <= px(1.) && (menu.origin.y - at.y).abs() <= px(1.),
        "menu at {:?}, clicked {at:?}",
        menu.origin
    );

    vcx.simulate_keystrokes("escape");
    let low = rows
        .iter()
        .max_by(|a, b| a.top().partial_cmp(&b.top()).unwrap())
        .unwrap();
    let edge = gpui::point(low.right() - px(3.), low.center().y);
    right_click(vcx, edge);
    let menu = vcx.debug_bounds("message-actions").expect("the menu");
    assert!(
        menu.right() <= window.width && menu.bottom() <= window.height,
        "menu {menu:?} leaves the window"
    );
    assert!(menu.left() >= px(0.) && menu.top() >= px(0.));
    assert!(
        menu.right() > window.width - px(16.) && menu.bottom() > window.height - px(16.),
        "menu {menu:?} is not clamped to the edge next to {edge:?}"
    );

    vcx.simulate_keystrokes("escape");
    let id = view.read_with(vcx, |v, _| v.selected().cloned()).unwrap();
    view.update(vcx, |v, cx| v.open_menu(id, cx));
    vcx.run_until_parked();
    vcx.update(|w, cx| w.draw(cx).clear(cx));
    let menu = vcx.debug_bounds("message-actions").expect("the menu");
    assert!(
        menu.right() < edge.x - px(8.),
        "menu kept the point: {menu:?}"
    );
}

/// A press no part of the window sees: its title bar, another application.
fn press_outside_the_window(vcx: &mut gpui::VisualTestContext) {
    let gpui::PlatformInput::MouseDown(press) = gpui::PopupFrame::outside_press() else {
        panic!("not a press");
    };
    vcx.simulate_event(press);
    vcx.run_until_parked();
    vcx.update(|w, cx| w.draw(cx).clear(cx));
}

/// Where the platform shows popups beyond the window, the menu opens at the
/// pointer at its full size past the window's edge, inside the screen. The
/// window keeps the focus, and the menu's entries, Escape and a press outside
/// (of the menu or of the window) work as inside it.
#[gpui::test]
fn in_a_small_window_the_menu_opens_past_its_edge(cx: &mut TestAppContext) {
    let (_src, view, vcx) = setup(cx, n_msgs(40), false, all_caps());
    let events = Arc::new(std::sync::Mutex::new(Vec::new()));
    let ev = events.clone();
    vcx.update(|_, cx| {
        cx.subscribe(&view, move |_, e: &TimelineEvent, _| {
            ev.lock().unwrap().push(e.clone())
        })
        .detach()
    });
    let window = gpui::size(px(400.), px(300.));
    let screen = gpui::Bounds::new(
        gpui::point(px(-300.), px(-200.)),
        gpui::size(px(1600.), px(1000.)),
    );
    vcx.simulate_resize(window);
    vcx.update(|w, cx| {
        w.simulate_popup_room(Some(screen));
        w.focus(&view.read(cx).focus_handle(cx), cx);
        w.draw(cx).clear(cx);
    });
    let row = (0..40)
        .filter_map(|i| {
            let sel = format!("timeline-row-{}.000001", 1_000_000 + i * 600);
            vcx.debug_bounds(sel.leak())
        })
        .filter(|b| b.top() >= px(0.) && b.top() < window.height - px(10.))
        .max_by(|a, b| a.top().partial_cmp(&b.top()).unwrap())
        .expect("a row at the bottom of the window");
    let at = gpui::point(px(380.), row.top() + px(5.));

    right_click(vcx, at);
    let menu = vcx.debug_bounds("message-actions").expect("the menu");
    assert!(
        (menu.origin.x - at.x).abs() <= px(1.) && (menu.origin.y - at.y).abs() <= px(1.),
        "menu at {:?}, clicked {at:?}",
        menu.origin
    );
    assert!(
        menu.right() > window.width && menu.bottom() > window.height,
        "menu {menu:?} stays in the window"
    );
    assert!(
        menu.right() <= screen.right() && menu.bottom() <= screen.bottom(),
        "menu {menu:?} leaves the screen"
    );
    vcx.update(|w, cx| {
        assert!(
            view.read(cx).focus_handle(cx).contains_focused(w, cx),
            "the window keeps the focus"
        );
    });

    vcx.simulate_keystrokes("escape");
    vcx.update(|w, cx| w.draw(cx).clear(cx));
    assert!(vcx.debug_bounds("message-actions").is_none(), "Escape");

    right_click(vcx, at);
    assert!(vcx.debug_bounds("message-actions").is_some());
    press_outside_the_window(vcx);
    assert!(
        vcx.debug_bounds("message-actions").is_none(),
        "a press outside the window"
    );

    right_click(vcx, at);
    vcx.simulate_click(gpui::point(px(20.), px(20.)), gpui::Modifiers::none());
    vcx.update(|w, cx| w.draw(cx).clear(cx));
    assert!(
        vcx.debug_bounds("message-actions").is_none(),
        "a press elsewhere in the window"
    );

    right_click(vcx, at);
    let nodes = common::a11y_nodes(vcx);
    assert!(
        common::has_node(&nodes, "MenuItem", "Open in new window"),
        "a screen reader finds the entries: {nodes:?}"
    );
    let entry = vcx
        .debug_bounds("message-action-OpenInNewWindow")
        .expect("the entry");
    assert!(entry.center().y > window.height || entry.center().x > window.width);
    vcx.simulate_click(entry.center(), gpui::Modifiers::none());
    vcx.run_until_parked();
    assert!(
        events
            .lock()
            .unwrap()
            .iter()
            .any(|e| matches!(e, TimelineEvent::OpenInNewWindow(_))),
        "an entry past the edge runs"
    );
}

/// Near the screen's own edge the menu is pushed back inside the screen.
#[gpui::test]
fn the_menu_stays_inside_the_screen(cx: &mut TestAppContext) {
    let (_src, _view, vcx) = setup(cx, n_msgs(40), false, all_caps());
    vcx.simulate_resize(gpui::size(px(400.), px(300.)));
    // The window sits 50 px from the screen's right and bottom edges.
    let screen = gpui::Bounds::from_corners(
        gpui::point(px(-1000.), px(-700.)),
        gpui::point(px(450.), px(350.)),
    );
    vcx.update(|w, cx| {
        w.simulate_popup_room(Some(screen));
        w.draw(cx).clear(cx);
    });
    right_click(vcx, gpui::point(px(390.), px(200.)));
    let menu = vcx.debug_bounds("message-actions").expect("the menu");
    assert!(
        menu.right() <= screen.right() && menu.bottom() <= screen.bottom(),
        "menu {menu:?} leaves the screen"
    );
    assert!(
        menu.right() > px(400.) && menu.bottom() > px(300.),
        "menu {menu:?} is held in the window"
    );
}

/// Escape closes the menu without running anything.
#[gpui::test]
fn escape_closes_the_actions_menu(cx: &mut TestAppContext) {
    let mine = m("2000000.000001", "u1");
    let (_src, view, vcx) = setup(cx, vec![mine.clone()], false, all_caps());
    vcx.update(|w, cx| w.focus(&view.read(cx).focus_handle(cx), cx));
    view.update(vcx, |v, cx| v.open_menu(mine.id.clone(), cx));
    vcx.run_until_parked();
    assert!(vcx.debug_bounds("message-actions").is_some());
    vcx.simulate_keystrokes("escape");
    vcx.run_until_parked();
    assert!(vcx.debug_bounds("message-actions").is_none());
}

/// Open in new window asks the host to pop the conversation out, and closes
/// the menu.
#[gpui::test]
fn open_in_new_window_is_a_menu_action(cx: &mut TestAppContext) {
    let mine = m("2000000.000001", "u1");
    let (_src, view, vcx) = setup(cx, vec![mine.clone()], false, all_caps());
    let events = Arc::new(std::sync::Mutex::new(Vec::new()));
    let ev = events.clone();
    vcx.update(|_, cx| {
        cx.subscribe(&view, move |_, e: &TimelineEvent, _| {
            ev.lock().unwrap().push(e.clone())
        })
        .detach()
    });
    view.update(vcx, |v, cx| v.open_menu(mine.id.clone(), cx));
    vcx.run_until_parked();
    let b = vcx
        .debug_bounds("message-action-OpenInNewWindow")
        .expect("the window action");
    vcx.simulate_click(b.center(), gpui::Modifiers::none());
    vcx.run_until_parked();
    assert_eq!(
        events.lock().unwrap().clone(),
        vec![TimelineEvent::OpenInNewWindow(mine.id.clone())]
    );
    assert!(vcx.debug_bounds("message-actions").is_none());
}

/// Each action shows the key the keymap really binds to it; actions without
/// a timeline binding show none.
#[gpui::test]
fn the_menu_shows_each_actions_bound_key(cx: &mut TestAppContext) {
    let mine = m("2000000.000001", "u1");
    let (_src, view, vcx) = setup(cx, vec![mine.clone()], false, every_capability());
    bind_timeline_keys(vcx);
    view.update(vcx, |v, cx| v.open_menu(mine.id.clone(), cx));
    vcx.run_until_parked();
    for sel in [
        "message-action-key-ReplyInThread",
        "message-action-key-AddReaction",
        "message-action-key-Edit",
        "message-action-key-Delete",
    ] {
        assert!(vcx.debug_bounds(sel).is_some(), "{sel} shows its key");
    }
    assert!(
        vcx.debug_bounds("message-action-key-OpenInNewWindow")
            .is_none(),
        "no timeline key opens a window"
    );
}

#[gpui::test]
fn a_density_change_relayouts_the_list(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let paths = settings::ConfigPaths::at(dir.path().join("cfg"));
    std::fs::create_dir_all(&paths.root).unwrap();
    std::fs::write(&paths.settings, r#"{"density": "compact"}"#).unwrap();
    let settings_file = paths.settings.clone();
    cx.update(|cx| cx.set_global(settings::SettingsStore::load(paths)));
    let (_src, view, vcx) = setup(cx, n_msgs(5), false, all_caps());
    assert_eq!(
        view.read_with(vcx, |t, _| t.density()),
        settings::Density::Compact
    );
    std::fs::write(&settings_file, r#"{"density": "cozy"}"#).unwrap();
    vcx.update(|_, cx| {
        cx.update_global::<settings::SettingsStore, _>(|s, _| {
            s.reload();
        })
    });
    vcx.run_until_parked();
    assert_eq!(
        view.read_with(vcx, |t, _| t.density()),
        settings::Density::Cozy
    );
}

#[gpui::test]
fn display_settings_apply_on_reload(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let paths = settings::ConfigPaths::at(dir.path().join("cfg"));
    std::fs::create_dir_all(&paths.root).unwrap();
    std::fs::write(&paths.settings, "{}").unwrap();
    let file = paths.settings.clone();
    cx.update(|cx| cx.set_global(settings::SettingsStore::load(paths)));
    let (_src, view, vcx) = setup(cx, n_msgs(3), false, all_caps());
    assert!(view.read_with(vcx, |t, _| t.shows_avatars()));
    assert!(vcx.debug_bounds("message-avatar").is_some());
    assert_eq!(
        view.read_with(vcx, |t, _| t.code_font().to_string()),
        "JetBrains Mono"
    );
    std::fs::write(
        &file,
        r#"{"buffer_font_family": "Menlo",
            "messages": {"show_avatars": false, "clock": "12h", "inline_images": "always"}}"#,
    )
    .unwrap();
    vcx.update(|_, cx| {
        cx.update_global::<settings::SettingsStore, _>(|s, _| {
            s.reload();
        })
    });
    vcx.run_until_parked();
    assert!(!view.read_with(vcx, |t, _| t.shows_avatars()));
    assert!(
        vcx.debug_bounds("message-avatar").is_none(),
        "hidden avatars are not drawn"
    );
    assert_eq!(
        view.read_with(vcx, |t, _| t.code_font().to_string()),
        "Menlo"
    );
    assert_eq!(view.read_with(vcx, |t, _| t.clock()), settings::Clock::H12);
    assert_eq!(
        view.read_with(vcx, |t, _| t.inline_images()),
        settings::InlineImages::Always
    );
}

#[gpui::test]
fn failed_message_offers_retry_delete_and_copy(cx: &mut TestAppContext) {
    let mut ok = m("1000.000001", "u2");
    ok.text = Arc::from("delivered");
    let mut failed = m("2000.000001", "u1");
    failed.text = Arc::from("lost words");
    failed.state = DeliveryState::Failed("network".into());
    failed.client_msg_id = Some(domain::test_support::cmid("f1"));
    let (src, _view, vcx) = setup(cx, vec![ok, failed], false, all_caps());
    // Delivered rows show no actions.
    assert!(
        vcx.debug_bounds("message-failed-retry-1000.000001")
            .is_none()
    );
    for sel in [
        "message-failed-retry-2000.000001",
        "message-failed-delete-2000.000001",
        "message-failed-copy-2000.000001",
    ] {
        let b = vcx
            .debug_bounds(sel)
            .unwrap_or_else(|| panic!("{sel} is shown"));
        vcx.simulate_click(b.center(), gpui::Modifiers::none());
    }
    src.read_with(vcx, |s, _| {
        assert_eq!(s.retries, [domain::test_support::cmid("f1")]);
        assert_eq!(s.discards, [domain::test_support::cmid("f1")]);
    });
    assert_eq!(
        vcx.read_from_clipboard().and_then(|c| c.text()).as_deref(),
        Some("lost words")
    );
}

fn open_with_marker(
    cx: &mut TestAppContext,
    unread: bool,
    read_ix: usize,
) -> (
    Entity<Src>,
    Entity<Timeline<Src>>,
    &mut gpui::VisualTestContext,
) {
    open_with_marker_at(cx, unread, Some(read_ix), false)
}

/// `read_ix: None` puts the marker before every loaded message; `more` says
/// older history is still unloaded.
fn open_with_marker_at(
    cx: &mut TestAppContext,
    unread: bool,
    read_ix: Option<usize>,
    more: bool,
) -> (
    Entity<Src>,
    Entity<Timeline<Src>>,
    &mut gpui::VisualTestContext,
) {
    cx.update(|cx| {
        themes::init_default(cx);
        components::init(cx);
    });
    let ms = n_msgs(4);
    let mut state = WorkspaceState::new(WorkspaceKey::new("fake", "w1"), 1000);
    state.members.insert(uid("u2"), member("u2", "Bob"));
    let mut c = domain::test_support::conv("C1", "general");
    c.unread = unread;
    c.last_read = Some(match read_ix {
        Some(i) => ms[i].id.ts.clone(),
        None => domain::test_support::ts("500.000001"),
    });
    state.conversations.insert(cid("C1"), c);
    let mut s = Src {
        state,
        me: uid("u1"),
        caps: all_caps(),
        loads: vec![],
        edits: vec![],
        deletes: vec![],
        unreads: vec![],
        focus: vec![],
        latest: vec![],
        jumps: vec![],
        profiles: vec![],
        retries: vec![],
        discards: vec![],
        failed: false,
        history_retries: vec![],
        expired: false,
        members_rev: None,
        shown_rev: None,
        live: Default::default(),
    };
    s.load(ms, more);
    let src = cx.new(|_| s);
    let src2 = src.clone();
    let (view, vcx) =
        cx.add_window_view(move |_w, cx| Timeline::new(src2, cid("C1"), Clock::H24, cx));
    vcx.run_until_parked();
    (src, view, vcx)
}

#[gpui::test]
fn day_divider_opens_the_window(cx: &mut TestAppContext) {
    let (_s, _v, vcx) = setup(cx, n_msgs(3), false, all_caps());
    assert!(vcx.debug_bounds("timeline-day-divider").is_some());
    assert!(vcx.debug_bounds("timeline-new-divider").is_none());
}

#[gpui::test]
fn new_divider_shows_above_first_unread_and_stays_while_reading(cx: &mut TestAppContext) {
    let (src, _v, vcx) = open_with_marker(cx, true, 1);
    let new = vcx.debug_bounds("timeline-new-divider").expect("divider");
    let third = vcx.debug_bounds("timeline-row-1000000.000001").is_some();
    assert!(third);
    let below = vcx.debug_bounds("timeline-row-1001200.000001").unwrap();
    assert!(new.bottom() <= below.top());
    // Reading everything (the marker advances) does not move the divider.
    src.update(vcx, |s, cx| {
        let c = s.state.conversations.get_mut(&cid("C1")).unwrap();
        c.unread = false;
        c.last_read = Some(domain::test_support::ts("1001800.000001"));
        cx.notify();
    });
    vcx.run_until_parked();
    assert!(vcx.debug_bounds("timeline-new-divider").is_some());
}

#[gpui::test]
fn a_pop_out_timeline_shows_the_pop_outs_own_marker(cx: &mut TestAppContext) {
    let (src, _v, vcx) = open_with_marker(cx, true, 1);
    let ms = n_msgs(4);
    src.update(vcx, |s, _| {
        s.state.windows.clear();
        domain::reduce(&mut s.state, domain::Input::OpenUnfocused(cid("C1")));
        // The main view arrives later, further read.
        s.state.conversations.get_mut(&cid("C1")).unwrap().last_read = Some(ms[2].id.ts.clone());
        domain::reduce(&mut s.state, domain::Input::Open(cid("C1")));
        s.state.windows.clear();
    });
    let src2 = src.clone();
    let (_view, vcx) = vcx.add_window_view(move |_w, cx| {
        let mut t = Timeline::new(src2, cid("C1"), Clock::H24, cx);
        t.set_popout(cx);
        t
    });
    src.update(vcx, |s, cx| {
        s.load(n_msgs(4), false);
        cx.notify();
    });
    vcx.run_until_parked();
    let new = vcx.debug_bounds("timeline-new-divider").expect("divider");
    let third = vcx.debug_bounds("timeline-row-1001200.000001").unwrap();
    let fourth = vcx.debug_bounds("timeline-row-1001800.000001").unwrap();
    assert!(new.bottom() <= third.top() && third.top() < fourth.top());
}

#[gpui::test]
fn no_new_divider_when_everything_is_read(cx: &mut TestAppContext) {
    let (_s, _v, vcx) = open_with_marker(cx, false, 1);
    assert!(vcx.debug_bounds("timeline-new-divider").is_none());
}

#[gpui::test]
fn new_divider_waits_for_the_window_to_reach_the_marker(cx: &mut TestAppContext) {
    // Marker older than the loaded page and more history to load: unknown yet.
    let (src, _v, vcx) = open_with_marker_at(cx, true, None, true);
    assert!(vcx.debug_bounds("timeline-new-divider").is_none());
    // History is exhausted: the first loaded message is the first unread one.
    let ms = n_msgs(4);
    src.update(vcx, |s, cx| {
        s.load(ms, false);
        cx.notify();
    });
    vcx.run_until_parked();
    assert!(vcx.debug_bounds("timeline-new-divider").is_some());
}

#[gpui::test]
fn day_labels_follow_the_local_date_without_a_timer(cx: &mut TestAppContext) {
    use components::timeline_dividers::DayLabel;
    let (src, view, vcx) = setup(cx, n_msgs(3), false, all_caps());
    let at = |secs: i64| {
        std::sync::Arc::new(domain::FixedNow(
            jiff::Timestamp::from_second(secs).unwrap(),
        )) as std::sync::Arc<dyn domain::Now>
    };
    vcx.update(|_, cx| {
        components::set_time_zone(cx, TimeZone::UTC);
        cx.set_global(components::NowGlobal(at(1_000_000 + 3_600)));
    });
    src.update(vcx, |_, cx| cx.notify());
    vcx.run_until_parked();
    assert_eq!(
        view.read_with(vcx, |v, _| v.leads()[0].day),
        Some(DayLabel::Today)
    );
    // The next local day, nothing else changed: only a notify is needed.
    vcx.update(|_, cx| cx.set_global(components::NowGlobal(at(1_000_000 + 86_400))));
    src.update(vcx, |_, cx| cx.notify());
    vcx.run_until_parked();
    assert_eq!(
        view.read_with(vcx, |v, _| v.leads()[0].day),
        Some(DayLabel::Yesterday)
    );
}

/// A notice or broadcast flip changes grouping without touching the text,
/// the id or the author: the cached layout must follow it.
#[gpui::test]
fn a_broadcast_flip_with_unchanged_content_regroups_the_row(cx: &mut TestAppContext) {
    let msgs = n_msgs(2);
    let mut a = msgs[0].clone();
    let mut b = msgs[1].clone();
    a.id.ts = domain::test_support::ts("1000000.000001");
    b.id.ts = domain::test_support::ts("1000060.000001");
    let (src, view, vcx) = setup(cx, vec![a.clone(), b.clone()], false, all_caps());
    assert_eq!(view.read_with(vcx, |v, _| v.grouped()), [false, true]);
    b.broadcast = true;
    src.update(vcx, |s, cx| {
        s.load(vec![a, b], false);
        cx.notify();
    });
    vcx.run_until_parked();
    assert_eq!(view.read_with(vcx, |v, _| v.grouped()), [false, false]);
}

fn direct_c1() -> domain::Conversation {
    let mut c = domain::test_support::conv("C1", "Bob");
    c.kind = domain::ConversationKind::Direct;
    c.peer = Some(uid("u2"));
    c
}

/// At the start of a direct message's history the intro sits above the first
/// message, with View profile and Share a file.
#[gpui::test]
fn direct_message_intro_at_history_start(cx: &mut TestAppContext) {
    let (src, _view, vcx) = setup_in(cx, n_msgs(3), false, all_caps(), Some(direct_c1()));
    vcx.update(|w, cx| w.draw(cx).clear(cx));
    let intro = vcx.debug_bounds("timeline-intro").expect("intro drawn");
    let first = vcx
        .debug_bounds("timeline-row-1000000.000001")
        .expect("first row drawn");
    assert!(intro.bottom() <= first.top());
    assert!(vcx.debug_bounds("timeline-intro-share").is_some());
    // No provider action adds people to a direct message.
    assert!(vcx.debug_bounds("timeline-intro-add").is_none());
    let b = vcx.debug_bounds("timeline-intro-profile").expect("profile");
    vcx.simulate_click(b.center(), gpui::Modifiers::none());
    assert_eq!(src.read_with(vcx, |s, _| s.profiles.clone()), [uid("u2")]);
}

#[gpui::test]
fn no_intro_while_older_history_remains(cx: &mut TestAppContext) {
    let (_src, _view, vcx) = setup_in(cx, n_msgs(3), true, all_caps(), Some(direct_c1()));
    vcx.update(|w, cx| w.draw(cx).clear(cx));
    assert!(vcx.debug_bounds("timeline-intro").is_none());
}

#[gpui::test]
fn no_intro_in_a_channel(cx: &mut TestAppContext) {
    let (_src, _view, vcx) = setup(cx, n_msgs(3), false, all_caps());
    vcx.update(|w, cx| w.draw(cx).clear(cx));
    assert!(vcx.debug_bounds("timeline-intro").is_none());
}

/// An empty direct message shows the intro instead of the empty line.
#[gpui::test]
fn empty_direct_message_shows_the_intro(cx: &mut TestAppContext) {
    let (_src, _view, vcx) = setup_in(cx, Vec::new(), false, all_caps(), Some(direct_c1()));
    vcx.update(|w, cx| w.draw(cx).clear(cx));
    assert!(vcx.debug_bounds("timeline-intro").is_some());
    assert!(vcx.debug_bounds("timeline-empty").is_none());
}

/// An empty channel shows the start of its history with the board's
/// suggestions; the host's cards run their actions.
#[gpui::test]
fn empty_channel_shows_the_start_intro_and_suggestions(cx: &mut TestAppContext) {
    let mut c = domain::test_support::conv("C1", "brand-assets");
    c.kind = domain::ConversationKind::Channel;
    let (_src, view, vcx) = setup_in(cx, Vec::new(), false, all_caps(), Some(c));
    let (adds, topics) = (
        std::rc::Rc::new(std::cell::Cell::new(0)),
        std::rc::Rc::new(std::cell::Cell::new(0)),
    );
    let add: components::ChannelIntroAction = {
        let adds = adds.clone();
        std::rc::Rc::new(move |_, _| adds.set(adds.get() + 1))
    };
    let topic: components::ChannelIntroAction = {
        let topics = topics.clone();
        std::rc::Rc::new(move |_, _| topics.set(topics.get() + 1))
    };
    view.update(vcx, |t, cx| {
        t.set_channel_intro_actions(
            components::ChannelIntroActions {
                add_people: Some(add),
                set_topic: Some(topic),
            },
            cx,
        )
    });
    vcx.update(|w, cx| w.draw(cx).clear(cx));
    assert!(vcx.debug_bounds("timeline-intro").is_some());
    assert!(vcx.debug_bounds("timeline-empty").is_none());
    for id in [
        "timeline-intro-add-people",
        "timeline-intro-set-topic",
        "timeline-intro-share",
    ] {
        assert!(vcx.debug_bounds(id).is_some(), "{id}");
    }
    let add = vcx.debug_bounds("timeline-intro-add-people").unwrap();
    vcx.simulate_click(add.center(), gpui::Modifiers::none());
    let topic = vcx.debug_bounds("timeline-intro-set-topic").unwrap();
    vcx.simulate_click(topic.center(), gpui::Modifiers::none());
    assert_eq!(adds.get(), 1);
    assert_eq!(topics.get(), 1);
}

/// A live message that arrives before the first history page is not the
/// start of history: no intro until the page says there is nothing older.
#[gpui::test]
fn no_intro_before_history_loads(cx: &mut TestAppContext) {
    let (_src, _view, vcx) = setup_with(cx, all_caps(), Some(direct_c1()), |s| {
        reduce(
            &mut s.state,
            Input::Provider(domain::ProviderEvent::MessagePosted(m(
                "1000000.000001",
                "u2",
            ))),
        );
    });
    vcx.update(|w, cx| w.draw(cx).clear(cx));
    assert!(vcx.debug_bounds("timeline-intro").is_none());
}

/// With the session expired nothing can be uploaded: no Share a file.
#[gpui::test]
fn intro_has_no_share_while_the_session_is_expired(cx: &mut TestAppContext) {
    let (_src, _view, vcx) = setup_with(cx, all_caps(), Some(direct_c1()), |s| {
        s.expired = true;
        s.load(n_msgs(2), false);
    });
    vcx.update(|w, cx| w.draw(cx).clear(cx));
    assert!(vcx.debug_bounds("timeline-intro").is_some());
    assert!(vcx.debug_bounds("timeline-intro-share").is_none());
}

/// The intro names the conversation as the header does, and a self DM gets
/// its own line.
#[test]
fn intro_copy_follows_the_header() {
    let l = common::en();
    let mut st = WorkspaceState::new(WorkspaceKey::new("fake", "w1"), 10);
    st.self_user = Some(uid("u1"));
    st.members.insert(uid("u1"), member("u1", "Me"));
    st.members.insert(uid("u2"), member("u2", "Bob"));
    let mut g = domain::test_support::conv("G1", "mpdm-bob--carla-1");
    g.kind = domain::ConversationKind::Group;
    g.participants = Arc::from([Arc::<str>::from("bob"), Arc::from("carla")]);
    let domain::timeline::Intro { title: name, line } =
        domain::timeline::intro_text(Some(&st), &g, &l);
    assert_eq!(name, components::header_info(&st, &g, &l).title);
    assert!(line.contains(&name), "{line}");
    let mut own = domain::test_support::conv("D9", "me");
    own.kind = domain::ConversationKind::Direct;
    own.peer = Some(uid("u1"));
    let line = domain::timeline::intro_text(Some(&st), &own, &l).line;
    assert!(line.starts_with("This is your space"), "{line}");
    let domain::timeline::Intro { title: name, line } =
        domain::timeline::intro_text(Some(&st), &direct_c1(), &l);
    assert_eq!(name, "Bob");
    assert_eq!(
        line,
        "This is the start of your conversation with Bob. Messages here are only between the two of you."
    );
}

/// The server confirming a send gives it a new id (its ts) but not a new row:
/// the selection follows it, the list is not reset (a lone row used to be
/// replaced wholesale) and the scroll position stays.
#[gpui::test]
fn a_confirmed_send_keeps_its_row_selection_and_scroll(cx: &mut TestAppContext) {
    let sent = |ts: &str, state: DeliveryState| {
        let mut x = m(ts, "u1");
        x.text = Arc::from("mine");
        x.client_msg_id = Some(domain::test_support::cmid("k1"));
        x.state = state;
        x
    };
    let mut ms = n_msgs(100);
    ms.push(sent("9000000.000001", DeliveryState::Pending));
    let (src, view, vcx) = setup(cx, ms.clone(), false, all_caps());
    let pending_id = ms[100].id.clone();
    view.update(vcx, |v, cx| v.select(Some(pending_id), cx));
    wheel(vcx, 300.0);
    assert!(!view.read_with(vcx, |v, _| v.is_at_bottom()));

    let acked = sent("9000003.000001", DeliveryState::Delivered);
    ms[100] = acked.clone();
    src.update(vcx, |s, cx| {
        s.load(ms.clone(), false);
        cx.notify();
    });
    vcx.run_until_parked();
    assert_eq!(
        view.read_with(vcx, |v, _| v.selected().cloned()),
        Some(acked.id.clone()),
        "the selection follows the confirmed message"
    );
    assert!(
        !view.read_with(vcx, |v, _| v.is_at_bottom()),
        "scroll unchanged"
    );
}

/// A clock the test moves.
struct Tick(std::sync::atomic::AtomicI64);

impl domain::Now for Tick {
    fn now(&self) -> jiff::Timestamp {
        jiff::Timestamp::from_second(self.0.load(std::sync::atomic::Ordering::SeqCst)).unwrap()
    }
}

/// A status whose time ran out leaves the message rows by itself: one timer
/// at the expiry repaints, with no session notification and no polling.
#[gpui::test]
fn an_expired_status_leaves_the_rows_at_its_expiry(cx: &mut TestAppContext) {
    use std::sync::atomic::Ordering;
    let (src, _view, vcx) = setup(cx, n_msgs(3), false, all_caps());
    let clock = Arc::new(Tick(std::sync::atomic::AtomicI64::new(1_000_010)));
    let now: Arc<dyn domain::Now> = clock.clone();
    vcx.update(|_, cx| {
        components::set_time_zone(cx, TimeZone::UTC);
        cx.set_global(components::NowGlobal(now));
    });
    src.update(vcx, |s, cx| {
        let mut bob = member("u2", "Bob");
        bob.status = Some(domain::Status {
            emoji: Some(domain::EmojiRef {
                shortcode: Arc::from("palm_tree"),
                unicode: Some(Arc::from("\u{1F334}")),
                skin_tone: None,
            }),
            text: Arc::from("Out"),
            expires: Some(1_000_060),
        });
        s.state.members.insert(uid("u2"), bob);
        cx.notify();
    });
    vcx.run_until_parked();
    vcx.update(|w, cx| w.draw(cx).clear(cx));
    assert!(vcx.debug_bounds("message-row-status").is_some(), "shown");

    // The time passes; nothing notifies the session.
    clock.0.store(1_000_061, Ordering::SeqCst);
    vcx.executor().advance_clock(Duration::from_secs(51));
    vcx.run_until_parked();
    vcx.update(|w, cx| w.draw(cx).clear(cx));
    assert!(vcx.debug_bounds("message-row-status").is_none(), "gone");
}

/// A session notification that left the window alone does not mirror it
/// again (no id and key lists, no hash of every message and reaction).
#[gpui::test]
fn unrelated_session_notification_does_not_mirror_the_window_again(cx: &mut TestAppContext) {
    let (src, view, vcx) = setup(cx, n_msgs(50), false, all_caps());
    vcx.run_until_parked();
    let before = view.read_with(vcx, |v, _| v.sync_passes());
    assert!(before > 0, "the window was mirrored once");
    for _ in 0..10 {
        src.update(vcx, |_, cx| cx.notify());
        vcx.run_until_parked();
    }
    assert_eq!(view.read_with(vcx, |v, _| v.sync_passes()), before);

    // A change of the window is mirrored.
    let first = src.read_with(vcx, |s, _| {
        s.state.windows[&cid("C1")].messages()[0].id.clone()
    });
    src.update(vcx, |s, cx| {
        reduce(
            &mut s.state,
            Input::Provider(domain::ProviderEvent::MessageDeleted(first.clone())),
        );
        cx.notify();
    });
    vcx.run_until_parked();
    assert_eq!(view.read_with(vcx, |v, _| v.sync_passes()), before + 1);
    assert_eq!(view.read_with(vcx, |v, _| v.leads().len()), 49);
}

/// With a source that tracks its members, the status expiries are looked for
/// again only when the window or a member changed, and the timer still
/// follows a status set while the window stays the same.
#[gpui::test]
fn status_expiries_are_scanned_only_when_the_window_or_a_member_changed(cx: &mut TestAppContext) {
    use std::sync::atomic::Ordering;
    let (src, view, vcx) = setup(cx, n_msgs(3), false, all_caps());
    let clock = Arc::new(Tick(std::sync::atomic::AtomicI64::new(1_000_010)));
    let now: Arc<dyn domain::Now> = clock.clone();
    vcx.update(|_, cx| {
        components::set_time_zone(cx, TimeZone::UTC);
        cx.set_global(components::NowGlobal(now));
    });
    src.update(vcx, |s, cx| {
        s.members_rev = Some(1);
        cx.notify();
    });
    vcx.run_until_parked();
    let scans = view.read_with(vcx, |v, _| v.status_scans());
    for _ in 0..10 {
        src.update(vcx, |_, cx| cx.notify());
        vcx.run_until_parked();
    }
    assert_eq!(view.read_with(vcx, |v, _| v.status_scans()), scans);

    src.update(vcx, |s, cx| {
        let mut bob = member("u2", "Bob");
        bob.status = Some(domain::Status {
            emoji: Some(domain::EmojiRef {
                shortcode: Arc::from("palm_tree"),
                unicode: Some(Arc::from("\u{1F334}")),
                skin_tone: None,
            }),
            text: Arc::from("Out"),
            expires: Some(1_000_060),
        });
        s.state.members.insert(uid("u2"), bob);
        s.members_rev = Some(2);
        cx.notify();
    });
    vcx.run_until_parked();
    assert_eq!(view.read_with(vcx, |v, _| v.status_scans()), scans + 1);
    vcx.update(|w, cx| w.draw(cx).clear(cx));
    assert!(vcx.debug_bounds("message-row-status").is_some(), "shown");

    clock.0.store(1_000_061, Ordering::SeqCst);
    vcx.executor().advance_clock(Duration::from_secs(51));
    vcx.run_until_parked();
    vcx.update(|w, cx| w.draw(cx).clear(cx));
    assert!(vcx.debug_bounds("message-row-status").is_none(), "gone");
}

/// "Last reply 1 minute ago" moves on by itself: one timer at the next
/// relative-time step repaints a quiet conversation (no session
/// notification, no polling), and only once the step is really due.
#[gpui::test]
fn a_thread_summary_time_moves_on_without_any_session_event(cx: &mut TestAppContext) {
    use std::sync::atomic::Ordering;
    let (src, view, vcx) = setup(
        cx,
        n_msgs(3),
        false,
        Capabilities {
            threads: true,
            ..all_caps()
        },
    );
    let clock = Arc::new(Tick(std::sync::atomic::AtomicI64::new(1_000_010)));
    let now: Arc<dyn domain::Now> = clock.clone();
    vcx.update(|_, cx| {
        components::set_time_zone(cx, TimeZone::UTC);
        cx.set_global(components::NowGlobal(now));
    });
    let mut root = m("1000020.000001", "u2");
    root.reply_count = 2;
    root.latest_reply = Some(domain::MessageTs(Arc::from("1000005.000000")));
    let id = root.id.clone();
    src.update(vcx, |s, cx| {
        reduce(
            &mut s.state,
            Input::Provider(domain::ProviderEvent::MessagePosted(root)),
        );
        cx.notify();
    });
    vcx.run_until_parked();
    vcx.update(|w, cx| w.draw(cx).clear(cx));
    let text = |vcx: &mut gpui::VisualTestContext| {
        view.read_with(vcx, |v, cx| {
            v.thread_summary(&id, cx).unwrap().latest.to_string()
        })
    };
    let before = text(vcx);
    let renders = view.read_with(vcx, |v, _| v.renders());
    // Not yet at the step: the timer firing early draws nothing.
    vcx.executor().advance_clock(Duration::from_secs(30));
    vcx.run_until_parked();
    assert_eq!(view.read_with(vcx, |v, _| v.renders()), renders);
    clock.0.store(1_000_066, Ordering::SeqCst);
    vcx.executor().advance_clock(Duration::from_secs(30));
    vcx.run_until_parked();
    vcx.update(|w, cx| w.draw(cx).clear(cx));
    assert_ne!(text(vcx), before, "the words moved on");
    assert!(view.read_with(vcx, |v, _| v.renders()) > renders, "drawn");
}

/// The "Today" divider turns "Yesterday" at local midnight by itself: one
/// timer at the next midnight redraws a quiet conversation.
#[gpui::test]
fn the_day_dividers_roll_at_midnight_without_any_session_event(cx: &mut TestAppContext) {
    use components::timeline_dividers::DayLabel;
    use std::sync::atomic::Ordering;
    // 1_036_800 is a UTC midnight; the messages are on the day before it.
    let clock = Arc::new(Tick(std::sync::atomic::AtomicI64::new(1_036_790)));
    let now: Arc<dyn domain::Now> = clock.clone();
    cx.update(|cx| {
        components::set_time_zone(cx, TimeZone::UTC);
        cx.set_global(components::NowGlobal(now));
    });
    let (src, view, vcx) = setup(cx, n_msgs(3), false, all_caps());
    src.update(vcx, |s, cx| {
        s.members_rev = Some(7);
        cx.notify();
    });
    vcx.run_until_parked();
    let first = |vcx: &mut gpui::VisualTestContext| view.read_with(vcx, |v, _| v.leads()[0].day);
    assert_eq!(first(vcx), Some(DayLabel::Today));
    let renders = view.read_with(vcx, |v, _| v.renders());
    // Not at midnight yet: nothing draws.
    vcx.executor().advance_clock(Duration::from_secs(5));
    vcx.run_until_parked();
    assert_eq!(view.read_with(vcx, |v, _| v.renders()), renders);
    clock.0.store(1_036_801, Ordering::SeqCst);
    vcx.executor().advance_clock(Duration::from_secs(10));
    vcx.run_until_parked();
    vcx.update(|w, cx| w.draw(cx).clear(cx));
    assert_eq!(first(vcx), Some(DayLabel::Yesterday));
    assert!(view.read_with(vcx, |v, _| v.renders()) > renders, "drawn");
}

/// Enter on a selected message opens its actions menu (the keyboard's way to
/// the hover bar), and the selected row says so while the timeline has the
/// focus (board A11yFocus).
#[gpui::test]
fn enter_opens_the_selected_message_actions(cx: &mut TestAppContext) {
    let theirs = m("2000100.000001", "u2");
    let (_src, view, vcx) = setup(cx, vec![theirs.clone()], false, all_caps());
    vcx.update(|w, cx| w.focus(&view.read(cx).focus_handle(cx), cx));
    view.update(vcx, |v, cx| v.select(Some(theirs.id.clone()), cx));
    vcx.run_until_parked();
    vcx.update(|w, cx| w.draw(cx).clear(cx));
    assert!(
        vcx.debug_bounds("timeline-enter-hint").is_some(),
        "the hint shows"
    );
    vcx.dispatch_action(components::OpenActions);
    vcx.update(|w, cx| w.draw(cx).clear(cx));
    assert!(
        view.read_with(vcx, |v, _| v.menu_open_for().cloned()) == Some(theirs.id.clone()),
        "the menu opens on the selected message"
    );
    assert!(
        vcx.debug_bounds("timeline-enter-hint").is_none(),
        "and the hint goes"
    );
}

/// The hint sits centred on its row and inside it, so the last message above
/// the composer never clips it, and a longer translation stays on one line.
#[gpui::test]
fn the_enter_hint_is_centred_and_inside_the_last_row(cx: &mut TestAppContext) {
    let first = m("2000100.000001", "u2");
    let last = m("2000101.000001", "u2");
    let (_src, view, vcx) = setup(cx, vec![first, last.clone()], false, all_caps());
    vcx.update(|w, cx| w.focus(&view.read(cx).focus_handle(cx), cx));
    view.update(vcx, |v, cx| v.select(Some(last.id.clone()), cx));
    let mut height = None;
    for code in ["en", "es", "ca"] {
        vcx.update(|_, cx| i18n::gpui::set_pref(cx, i18n::LocalePref::Code(code.parse().unwrap())));
        view.update(vcx, |_, cx| cx.notify());
        vcx.run_until_parked();
        vcx.update(|w, cx| w.draw(cx).clear(cx));
        let hint = vcx.debug_bounds("timeline-enter-hint").expect("hint");
        let row = vcx
            .debug_bounds("timeline-row-2000101.000001")
            .expect("row");
        let list = vcx.debug_bounds("timeline-list").expect("list");
        assert!(
            (hint.center().y - row.center().y).abs() <= gpui::px(0.5),
            "{code}: centred: {hint:?} in {row:?}"
        );
        assert!(
            hint.top() >= row.top() && hint.bottom() <= row.bottom(),
            "{code}: inside the row: {hint:?} in {row:?}"
        );
        assert!(
            hint.bottom() <= list.bottom() && hint.right() <= list.right(),
            "{code}: fully visible: {hint:?} in {list:?}"
        );
        assert_eq!(
            *height.get_or_insert(hint.size.height),
            hint.size.height,
            "{code}: one line"
        );
    }
}

/// Someone else deletes `id`: the source's window loses it.
fn delete_remote(src: &Entity<Src>, vcx: &mut gpui::VisualTestContext, id: &MessageId) {
    src.update(vcx, |s, cx| {
        reduce(
            &mut s.state,
            Input::Provider(domain::ProviderEvent::MessageDeleted(id.clone())),
        );
        cx.notify();
    });
    vcx.run_until_parked();
}

/// A message that leaves the window takes its open menu, its selection and
/// its delete question with it: the host's dialog is told to close once, and
/// a late answer deletes nothing.
#[gpui::test]
fn a_message_that_leaves_the_window_drops_its_menu_selection_and_pending_delete(
    cx: &mut TestAppContext,
) {
    let mine = m("2000000.000001", "u1");
    let other = m("2000100.000001", "u1");
    let (src, view, vcx) = setup(cx, vec![mine.clone(), other.clone()], false, all_caps());
    vcx.update(|w, cx| w.focus(&view.read(cx).focus_handle(cx), cx));
    let events = Arc::new(std::sync::Mutex::new(Vec::new()));
    let ev = events.clone();
    vcx.update(|_, cx| {
        cx.subscribe(&view, move |_, e: &TimelineEvent, _| {
            ev.lock().unwrap().push(e.clone())
        })
        .detach()
    });
    view.update(vcx, |v, cx| v.select(Some(mine.id.clone()), cx));
    vcx.dispatch_action(DeleteMessage);
    view.update(vcx, |v, cx| v.open_menu(mine.id.clone(), cx));
    assert_eq!(
        view.read_with(vcx, |v, _| v.pending_delete().cloned()),
        Some(mine.id.clone())
    );
    assert_eq!(
        view.read_with(vcx, |v, _| v.menu_open_for().cloned()),
        Some(mine.id.clone())
    );

    delete_remote(&src, vcx, &mine.id);

    view.read_with(vcx, |v, _| {
        assert_eq!(v.menu_open_for(), None);
        assert_eq!(v.pending_delete(), None);
        assert_eq!(v.selected(), None);
    });
    let cancelled = events
        .lock()
        .unwrap()
        .iter()
        .filter(|e| **e == TimelineEvent::DeleteCancelled)
        .count();
    assert_eq!(cancelled, 1);
    // The answer arrives late: nothing is deleted.
    view.update(vcx, |v, cx| v.confirm_delete(cx));
    assert!(src.read_with(vcx, |s, _| s.deletes.is_empty()));
    // The focus the menu held is back on the timeline.
    vcx.run_until_parked();
    assert!(vcx.update(|w, cx| view.read(cx).focus_handle(cx).is_focused(w)));
}

/// The state of a message that stays is left alone when another one leaves.
#[gpui::test]
fn a_message_that_stays_keeps_its_menu_and_pending_delete(cx: &mut TestAppContext) {
    let mine = m("2000000.000001", "u1");
    let other = m("2000100.000001", "u1");
    let (src, view, vcx) = setup(cx, vec![mine.clone(), other.clone()], false, all_caps());
    vcx.update(|w, cx| w.focus(&view.read(cx).focus_handle(cx), cx));
    view.update(vcx, |v, cx| v.select(Some(mine.id.clone()), cx));
    vcx.dispatch_action(DeleteMessage);
    view.update(vcx, |v, cx| v.open_menu(mine.id.clone(), cx));

    delete_remote(&src, vcx, &other.id);

    view.read_with(vcx, |v, _| {
        assert_eq!(v.menu_open_for(), Some(&mine.id));
        assert_eq!(v.pending_delete(), Some(&mine.id));
        assert_eq!(v.selected(), Some(&mine.id));
    });
}

/// The emoji picker of a message that leaves the window closes: a picked
/// emoji would react to a message that is gone.
#[gpui::test]
fn a_message_that_leaves_the_window_closes_its_emoji_picker(cx: &mut TestAppContext) {
    let mine = m("2000000.000001", "u1");
    let other = m("2000100.000001", "u1");
    let (src, view, vcx) = setup(cx, vec![mine.clone(), other.clone()], false, all_caps());
    vcx.update(|w, cx| view.update(cx, |t, cx| t.open_picker(mine.id.clone(), w, cx)));
    vcx.run_until_parked();
    assert!(view.read_with(vcx, |t, _| t.picker().is_some()));

    delete_remote(&src, vcx, &mine.id);

    assert!(view.read_with(vcx, |t, _| t.picker().is_none()));
    assert!(vcx.update(|w, cx| view.read(cx).focus_handle(cx).is_focused(w)));
}

/// Selection only paints a row's highlight; it never changes a height, so
/// moving it must not mark rows for a new measure.
#[gpui::test]
fn moving_the_selection_does_not_remeasure_rows(cx: &mut TestAppContext) {
    let (_src, view, vcx) = setup(cx, n_msgs(100), false, all_caps());
    vcx.run_until_parked();
    let before = view.read_with(vcx, |t, _| t.remeasured_rows());
    for i in 3..8 {
        view.update(vcx, |t, cx| t.select(Some(id_at(i)), cx));
        vcx.run_until_parked();
    }
    let after = view.read_with(vcx, |t, _| t.remeasured_rows());
    assert!(after - before <= 2, "{} rows remeasured", after - before);
}

#[gpui::test]
fn set_editing_marks_the_row_without_selecting_it(cx: &mut TestAppContext) {
    let mut mine = m("2000000.000001", "u1");
    mine.text = Arc::from("mine");
    let (_src, view, vcx) = setup(cx, vec![mine.clone()], false, all_caps());
    assert!(vcx.debug_bounds("message-editing-chip").is_none());
    view.update(vcx, |v, cx| v.set_editing(Some(mine.id.clone()), cx));
    vcx.run_until_parked();
    assert!(vcx.debug_bounds("message-editing-chip").is_some());
    assert_eq!(view.read_with(vcx, |v, _| v.selected().cloned()), None);
    view.update(vcx, |v, cx| v.set_editing(None, cx));
    vcx.run_until_parked();
    assert!(vcx.debug_bounds("message-editing-chip").is_none());
}

/// Lets the notifications settle and the frames the window asked for run.
fn draw(vcx: &mut gpui::VisualTestContext) {
    vcx.run_until_parked();
}

/// With a source that tracks what the timeline shows, a notification that
/// changed neither that nor the window draws nothing; a bump draws once.
#[gpui::test]
fn a_notification_that_changed_nothing_shown_does_not_repaint(cx: &mut TestAppContext) {
    let (src, view, vcx) = setup(cx, n_msgs(3), false, all_caps());
    src.update(vcx, |s, cx| {
        s.shown_rev = Some(1);
        cx.notify();
    });
    draw(vcx);
    let renders = view.read_with(vcx, |v, _| v.renders());
    for _ in 0..5 {
        src.update(vcx, |_, cx| cx.notify());
        draw(vcx);
    }
    assert_eq!(view.read_with(vcx, |v, _| v.renders()), renders);

    src.update(vcx, |s, cx| {
        s.shown_rev = Some(2);
        cx.notify();
    });
    draw(vcx);
    assert_eq!(view.read_with(vcx, |v, _| v.renders()), renders + 1);

    src.update(vcx, |s, cx| {
        s.load(n_msgs(4), false);
        cx.notify();
    });
    draw(vcx);
    assert_eq!(view.read_with(vcx, |v, _| v.renders()), renders + 2);
}

/// A source that does not track the revision keeps drawing on every
/// notification.
#[gpui::test]
fn an_untracked_source_repaints_on_every_notification(cx: &mut TestAppContext) {
    let (src, view, vcx) = setup(cx, n_msgs(3), false, all_caps());
    draw(vcx);
    let renders = view.read_with(vcx, |v, _| v.renders());
    for _ in 0..3 {
        src.update(vcx, |_, cx| cx.notify());
        draw(vcx);
    }
    assert_eq!(view.read_with(vcx, |v, _| v.renders()), renders + 3);
}

/// The day divider's date menu. The clock is 1970-01-12 14:03 UTC, so
/// yesterday starts at 864000 (1970-01-11) and the messages sit on "today".
mod date_menu {
    use super::*;

    const NOW: i64 = 1_001_000;

    fn dated(
        cx: &mut TestAppContext,
    ) -> (
        Entity<Src>,
        Entity<Timeline<Src>>,
        &mut gpui::VisualTestContext,
    ) {
        cx.update(|cx| {
            components::set_time_zone(cx, TimeZone::UTC);
            components::set_now(
                cx,
                Arc::new(domain::FixedNow(jiff::Timestamp::from_second(NOW).unwrap())),
            );
        });
        setup(cx, n_msgs(3), false, all_caps())
    }

    fn click(vcx: &mut gpui::VisualTestContext, selector: &'static str) {
        let b = vcx
            .debug_bounds(selector)
            .unwrap_or_else(|| panic!("{selector} is not drawn"));
        vcx.simulate_click(b.center(), gpui::Modifiers::none());
        vcx.run_until_parked();
    }

    fn jumps(src: &Entity<Src>, vcx: &mut gpui::VisualTestContext) -> Vec<String> {
        src.read_with(vcx, |s, _| {
            s.jumps.iter().map(|(_, t)| t.0.to_string()).collect()
        })
    }

    #[gpui::test]
    fn the_pill_opens_and_closes_the_menu(cx: &mut TestAppContext) {
        let (src, _v, vcx) = dated(cx);
        assert!(vcx.debug_bounds("timeline-date-menu").is_none());
        click(vcx, "timeline-day-divider-pill-0");
        assert!(vcx.debug_bounds("timeline-date-menu").is_some());
        click(vcx, "timeline-day-divider-pill-0");
        assert!(
            vcx.debug_bounds("timeline-date-menu").is_none(),
            "a press on the pill closes the open menu"
        );
        assert!(jumps(&src, vcx).is_empty());
    }

    #[gpui::test]
    fn the_hairlines_do_not_open_it(cx: &mut TestAppContext) {
        let (_s, _v, vcx) = dated(cx);
        let row = vcx.debug_bounds("timeline-day-divider").unwrap();
        vcx.simulate_click(
            point(row.left() + px(40.0), row.center().y),
            gpui::Modifiers::none(),
        );
        vcx.run_until_parked();
        assert!(vcx.debug_bounds("timeline-date-menu").is_none());
    }

    #[gpui::test]
    fn yesterday_jumps_to_its_start_and_closes(cx: &mut TestAppContext) {
        let (src, _v, vcx) = dated(cx);
        click(vcx, "timeline-day-divider-pill-0");
        click(vcx, "timeline-date-yesterday");
        assert_eq!(jumps(&src, vcx), ["864000.000000"]);
        assert!(vcx.debug_bounds("timeline-date-menu").is_none());
    }

    #[gpui::test]
    fn a_calendar_day_jumps_and_a_later_day_does_nothing(cx: &mut TestAppContext) {
        let (src, _v, vcx) = dated(cx);
        click(vcx, "timeline-day-divider-pill-0");
        // 1970-01-13 is after today (1970-01-12).
        click(vcx, "timeline-date-day-1970-01-13");
        assert!(jumps(&src, vcx).is_empty());
        assert!(vcx.debug_bounds("timeline-date-menu").is_some());
        // 1970-01-05 starts at 4 * 86400.
        click(vcx, "timeline-date-day-1970-01-05");
        assert_eq!(jumps(&src, vcx), ["345600.000000"]);
        assert!(vcx.debug_bounds("timeline-date-menu").is_none());
    }

    #[gpui::test]
    fn escape_closes_it(cx: &mut TestAppContext) {
        let (src, _v, vcx) = dated(cx);
        click(vcx, "timeline-day-divider-pill-0");
        vcx.simulate_keystrokes("escape");
        vcx.run_until_parked();
        assert!(vcx.debug_bounds("timeline-date-menu").is_none());
        assert!(jumps(&src, vcx).is_empty());
    }

    #[gpui::test]
    fn the_month_buttons_move_the_calendar(cx: &mut TestAppContext) {
        let (_s, v, vcx) = dated(cx);
        click(vcx, "timeline-day-divider-pill-0");
        assert_eq!(v.read_with(vcx, |v, _| v.date_menu_view()), Some((1970, 1)));
        click(vcx, "timeline-date-prev-month");
        assert_eq!(
            v.read_with(vcx, |v, _| v.date_menu_view()),
            Some((1969, 12))
        );
        click(vcx, "timeline-date-next-month");
        assert_eq!(v.read_with(vcx, |v, _| v.date_menu_view()), Some((1970, 1)));
    }

    #[gpui::test]
    fn held_enter_on_a_month_button_moves_one_month(cx: &mut TestAppContext) {
        use crate::common::{bind_shipped_enter, focus_named, hold_key};
        let (_s, v, vcx) = dated(cx);
        bind_shipped_enter(vcx);
        click(vcx, "timeline-day-divider-pill-0");
        focus_named(vcx, |name| name == "Previous month");
        hold_key(vcx, "enter", 2);
        assert_eq!(
            v.read_with(vcx, |v, _| v.date_menu_view()),
            Some((1969, 12))
        );
        hold_key(vcx, "enter", 0);
        assert_eq!(
            v.read_with(vcx, |v, _| v.date_menu_view()),
            Some((1969, 11)),
            "the next press counts"
        );
    }

    /// macOS may never send the key-up of a letter pressed with Cmd: the
    /// next press on the same button still counts.
    #[gpui::test]
    fn a_cmd_chord_without_its_key_up_presses_again(cx: &mut TestAppContext) {
        use crate::common::focus_named;
        let (_s, v, vcx) = dated(cx);
        vcx.update(|_, cx| {
            cx.bind_keys([gpui::KeyBinding::new(
                "cmd-k",
                components::OpenActions,
                Some("Timeline && !TextInput"),
            )]);
        });
        click(vcx, "timeline-day-divider-pill-0");
        focus_named(vcx, |name| name == "Previous month");
        for _ in 0..2 {
            vcx.simulate_event(gpui::KeyDownEvent {
                keystroke: gpui::Keystroke::parse("cmd-k").expect("cmd-k parses"),
                is_held: false,
                prefer_character_input: false,
            });
            vcx.simulate_modifiers_change(gpui::Modifiers::none());
            vcx.run_until_parked();
        }
        assert_eq!(
            v.read_with(vcx, |v, _| v.date_menu_view()),
            Some((1969, 11))
        );
    }

    /// Two days of messages: a divider above each.
    fn two_days(
        cx: &mut TestAppContext,
    ) -> (
        Entity<Src>,
        Entity<Timeline<Src>>,
        &mut gpui::VisualTestContext,
    ) {
        cx.update(|cx| {
            components::set_time_zone(cx, TimeZone::UTC);
            components::set_now(
                cx,
                Arc::new(domain::FixedNow(jiff::Timestamp::from_second(NOW).unwrap())),
            );
        });
        let mut a = m("900000.000001", "u2");
        a.text = Arc::from("older");
        let mut b = m("1000000.000001", "u2");
        b.text = Arc::from("newer");
        setup(cx, vec![a, b], false, all_caps())
    }

    #[gpui::test]
    fn a_press_on_another_dividers_pill_opens_that_menu(cx: &mut TestAppContext) {
        let (_s, v, vcx) = two_days(cx);
        click(vcx, "timeline-day-divider-pill-0");
        let first = v.read_with(vcx, |v, _| v.date_menu_ts().cloned());
        assert!(first.is_some());
        click(vcx, "timeline-day-divider-pill-1");
        let second = v.read_with(vcx, |v, _| v.date_menu_ts().cloned());
        assert!(second.is_some(), "the press on B's pill opens B's menu");
        assert_ne!(first, second);
    }

    #[gpui::test]
    fn the_menu_flips_above_the_pill_when_there_is_no_room_below(cx: &mut TestAppContext) {
        let (_s, _v, vcx) = dated(cx);
        // The list sits at the bottom: the pill ends up low, with room for the
        // menu above it but not below.
        vcx.simulate_resize(gpui::size(px(800.0), px(600.0)));
        vcx.run_until_parked();
        click(vcx, "timeline-day-divider-pill-0");
        let pill = vcx.debug_bounds("timeline-day-divider-pill-0").unwrap();
        let menu = vcx.debug_bounds("timeline-date-menu").unwrap();
        assert!(
            menu.bottom() <= pill.top() || menu.top() >= pill.bottom(),
            "the menu {menu:?} covers its pill {pill:?}"
        );
        assert!(
            menu.bottom() <= pill.top(),
            "the menu {menu:?} is not above {pill:?}"
        );
    }

    #[gpui::test]
    fn opening_the_menu_focuses_its_first_item(cx: &mut TestAppContext) {
        let (_s, v, vcx) = dated(cx);
        click(vcx, "timeline-day-divider-pill-0");
        assert!(vcx.update(|w, cx| v.read(cx).date_menu_focus().is_focused(w)));
    }

    #[gpui::test]
    fn a_calendar_pick_returns_the_focus_to_the_timeline(cx: &mut TestAppContext) {
        let (_s, v, vcx) = dated(cx);
        click(vcx, "timeline-day-divider-pill-0");
        click(vcx, "timeline-date-day-1970-01-05");
        assert!(vcx.update(|w, cx| v.read(cx).focus_handle(cx).is_focused(w)));
    }

    #[gpui::test]
    fn the_menu_closes_when_its_message_leaves_the_window(cx: &mut TestAppContext) {
        let (s, v, vcx) = dated(cx);
        click(vcx, "timeline-day-divider-pill-0");
        assert!(v.read_with(vcx, |v, _| v.date_menu_view()).is_some());
        delete_remote(&s, vcx, &id_at(0));
        assert_eq!(v.read_with(vcx, |v, _| v.date_menu_view()), None);
    }
}

/// A grouped follow-up shows its time in the gutter only while hovered, with
/// the full date in the time's tooltip, and without moving the row.
#[gpui::test]
fn hovering_a_grouped_row_shows_its_time_in_the_gutter(cx: &mut TestAppContext) {
    let ms = vec![m("2000000.000001", "u2"), m("2000060.000001", "u2")];
    let (_src, _view, vcx) = setup(cx, ms, false, every_capability());
    let head = vcx.debug_bounds("timeline-row-2000000.000001").unwrap();
    let row = vcx.debug_bounds("timeline-row-2000060.000001").unwrap();
    assert!(vcx.debug_bounds("message-gutter-time").is_none());
    vcx.simulate_mouse_move(head.center(), None, gpui::Modifiers::none());
    vcx.run_until_parked();
    assert!(
        vcx.debug_bounds("message-gutter-time").is_none(),
        "the first message of a group already shows its time"
    );
    vcx.simulate_mouse_move(row.center(), None, gpui::Modifiers::none());
    vcx.run_until_parked();
    let time = vcx
        .debug_bounds("message-gutter-time")
        .expect("gutter time");
    assert!(
        time.right() <= row.left() + px(80.),
        "it sits in the gutter"
    );
    assert!(time.top() >= row.top() && time.bottom() <= row.bottom());
    assert_eq!(
        vcx.debug_bounds("timeline-row-2000060.000001").unwrap(),
        row,
        "no layout shift"
    );
    let full = components::format_date_time(
        &domain::test_support::ts("2000060.000001"),
        Clock::H24,
        &TimeZone::system(),
        &common::en(),
    );
    vcx.simulate_mouse_move(time.center(), None, gpui::Modifiers::none());
    vcx.run_until_parked();
    vcx.executor().advance_clock(Duration::from_secs(1));
    vcx.run_until_parked();
    vcx.update(|w, cx| w.draw(cx).clear(cx));
    assert!(
        vcx.debug_bounds(format!("tooltip-{full}").leak()).is_some(),
        "the tooltip holds {full}"
    );
    vcx.simulate_mouse_move(point(px(0.), px(0.)), None, gpui::Modifiers::none());
    vcx.run_until_parked();
    assert!(vcx.debug_bounds("message-gutter-time").is_none());
}
/// Every row of the message "More actions" menu is named after its label
/// (PAR-146).
#[gpui::test]
fn every_message_menu_item_is_named_by_its_label(cx: &mut TestAppContext) {
    let mine = m("2000000.000001", "u1");
    let (_src, view, vcx) = setup(cx, vec![mine.clone()], false, all_caps());
    view.update(vcx, |v, cx| v.open_menu(mine.id.clone(), cx));
    vcx.run_until_parked();
    let l = common::en();
    let mut labels: Vec<String> = view.read_with(vcx, |v, cx| {
        v.actions(&mine.id, cx)
            .into_iter()
            .map(|a| a.label(&l))
            .collect()
    });
    labels.sort();
    assert!(labels.len() > 1, "{labels:?}");
    assert_eq!(common::menu_item_names(vcx), labels);
}

fn empty_text_hello(cx: &mut TestAppContext, mode: Mode) {
    mode.apply(cx);
    let (_s, _view, vcx) = setup(cx, vec![], false, all_caps());
    assert_hello(vcx, "timeline-empty", mode);
}

fn empty_intro_hello(cx: &mut TestAppContext, mode: Mode) {
    mode.apply(cx);
    let (_s, _view, vcx) = setup_in(cx, vec![], false, all_caps(), Some(direct_c1()));
    assert_hello(vcx, "timeline-intro", mode);
}

/// The first page replaces the skeleton: it fades in over it, then only the
/// messages are left.
fn first_page_handoff(cx: &mut TestAppContext, mode: Mode) {
    mode.apply(cx);
    let (src, _view, vcx) = setup_with(cx, all_caps(), None, |_| {});
    assert!(vcx.debug_bounds("timeline-loading").is_some());
    src.update(vcx, |s, cx| {
        s.load(n_msgs(3), false);
        cx.notify();
    });
    vcx.run_until_parked();
    assert_eq!(
        vcx.debug_bounds("timeline-loading").is_some(),
        mode == Mode::Live,
        "the skeleton stays under the content while it fades in"
    );
    advance(vcx, past_base());
    assert!(vcx.debug_bounds("timeline-loading").is_none());
    assert!(vcx.debug_bounds("timeline-row-1000000.000001").is_some());
    assert_no_frames(vcx);
}

/// A conversation that was already loaded does not fade in.
#[gpui::test]
fn a_loaded_conversation_does_not_fade_in(cx: &mut TestAppContext) {
    let (_s, _view, vcx) = setup(cx, n_msgs(3), false, all_caps());
    assert_no_frames(vcx);
}

#[gpui::test]
fn the_empty_conversation_says_hello(cx: &mut TestAppContext) {
    empty_text_hello(cx, Mode::Live);
}

#[gpui::test]
fn the_empty_conversation_says_hello_reduced(cx: &mut TestAppContext) {
    empty_text_hello(cx, Mode::Reduced);
}

#[gpui::test]
fn the_empty_conversation_says_hello_frozen(cx: &mut TestAppContext) {
    empty_text_hello(cx, Mode::Frozen);
}

#[gpui::test]
fn the_empty_intro_says_hello(cx: &mut TestAppContext) {
    empty_intro_hello(cx, Mode::Live);
}

#[gpui::test]
fn the_empty_intro_says_hello_reduced(cx: &mut TestAppContext) {
    empty_intro_hello(cx, Mode::Reduced);
}

#[gpui::test]
fn the_empty_intro_says_hello_frozen(cx: &mut TestAppContext) {
    empty_intro_hello(cx, Mode::Frozen);
}

#[gpui::test]
fn the_first_page_fades_in_over_the_skeleton(cx: &mut TestAppContext) {
    first_page_handoff(cx, Mode::Live);
}

#[gpui::test]
fn the_first_page_fades_in_over_the_skeleton_reduced(cx: &mut TestAppContext) {
    first_page_handoff(cx, Mode::Reduced);
}

#[gpui::test]
fn the_first_page_fades_in_over_the_skeleton_frozen(cx: &mut TestAppContext) {
    first_page_handoff(cx, Mode::Frozen);
}

/// The ground of the timeline pane.
fn timeline_ground(cx: &gpui::App) -> gpui::Hsla {
    use themes::ActiveTheme as _;
    cx.theme().colors().background
}

/// Loads `ms` into a conversation that shows its skeleton and checks the frame
/// half way through the fade, then the end.
fn mid_fade_covers_the_skeleton(
    cx: &mut TestAppContext,
    ms: Vec<Message>,
    conversation: Option<domain::Conversation>,
) {
    let (src, _view, vcx) = setup_with(cx, all_caps(), conversation, |_| {});
    src.update(vcx, |s, cx| {
        s.load(ms, false);
        cx.notify();
    });
    vcx.run_until_parked();
    advance(vcx, mid_fade());
    assert_ground_covers_skeleton(vcx, "timeline-list", timeline_ground);
    advance(vcx, past_base());
    assert!(vcx.debug_bounds("timeline-loading").is_none());
    assert_no_frames(vcx);
}

#[gpui::test]
fn the_first_page_covers_the_skeleton_as_it_fades_in(cx: &mut TestAppContext) {
    mid_fade_covers_the_skeleton(cx, n_msgs(3), None);
}

#[gpui::test]
fn the_empty_note_covers_the_skeleton_as_it_fades_in(cx: &mut TestAppContext) {
    mid_fade_covers_the_skeleton(cx, vec![], None);
}

#[gpui::test]
fn the_empty_intro_covers_the_skeleton_as_it_fades_in(cx: &mut TestAppContext) {
    mid_fade_covers_the_skeleton(cx, vec![], Some(direct_c1()));
}

/// Enter on a focused row of a menu inside the timeline, with the binding the
/// app ships: it runs that row and never the message's actions.
mod enter_in_menus {
    use super::*;
    use crate::common::{bind_shipped_enter, focus_named, settle};

    const NOW: i64 = 1_001_000;

    /// Three messages, the first selected and the timeline focused.
    fn selected(
        cx: &mut TestAppContext,
    ) -> (
        Entity<Src>,
        Entity<Timeline<Src>>,
        MessageId,
        &mut gpui::VisualTestContext,
    ) {
        cx.update(|cx| {
            components::set_time_zone(cx, TimeZone::UTC);
            components::set_now(
                cx,
                Arc::new(domain::FixedNow(jiff::Timestamp::from_second(NOW).unwrap())),
            );
        });
        let (src, view, vcx) = setup(cx, n_msgs(3), false, every_capability());
        bind_shipped_enter(vcx);
        let id = MessageId {
            conversation: cid("C1"),
            ts: domain::test_support::ts("1000000.000001"),
        };
        vcx.update(|w, cx| w.focus(&view.read(cx).focus_handle(cx), cx));
        view.update(vcx, |t, cx| t.select(Some(id.clone()), cx));
        vcx.run_until_parked();
        (src, view, id, vcx)
    }

    fn enter(vcx: &mut gpui::VisualTestContext) {
        vcx.simulate_keystrokes("enter");
        vcx.run_until_parked();
    }

    fn open_date_menu(vcx: &mut gpui::VisualTestContext) {
        let pill = vcx
            .debug_bounds("timeline-day-divider-pill-0")
            .expect("the day pill");
        vcx.simulate_click(pill.center(), gpui::Modifiers::none());
        vcx.run_until_parked();
        assert!(vcx.debug_bounds("timeline-date-menu").is_some());
    }

    #[gpui::test]
    fn enter_on_a_message_actions_row_runs_it_once(cx: &mut TestAppContext) {
        let (src, view, id, vcx) = selected(cx);
        enter(vcx);
        assert!(
            vcx.debug_bounds("message-actions").is_some(),
            "Enter on the selected message opens its menu"
        );
        focus_named(vcx, |name| name == "Mark unread");
        enter(vcx);
        assert_eq!(src.read_with(vcx, |s, _| s.unreads.clone()), vec![id]);
        assert_eq!(view.read_with(vcx, |v, _| v.menu_open_for().cloned()), None);
        settle(vcx);
        assert!(vcx.debug_bounds("message-actions").is_none());
    }

    #[gpui::test]
    fn enter_on_a_quick_date_jumps_once(cx: &mut TestAppContext) {
        let (src, view, _, vcx) = selected(cx);
        open_date_menu(vcx);
        // The keyboard is on the first quick date already.
        enter(vcx);
        assert_eq!(src.read_with(vcx, |s, _| s.jumps.len()), 1);
        assert_eq!(view.read_with(vcx, |v, _| v.menu_open_for().cloned()), None);
        assert_eq!(view.read_with(vcx, |v, _| v.date_menu_view()), None);
    }

    #[gpui::test]
    fn enter_on_the_previous_month_button_shows_it(cx: &mut TestAppContext) {
        let (src, view, _, vcx) = selected(cx);
        open_date_menu(vcx);
        assert!(vcx.debug_bounds("timeline-date-day-1969-12-10").is_none());
        focus_named(vcx, |name| name == "Previous month");
        enter(vcx);
        assert!(vcx.debug_bounds("timeline-date-day-1969-12-10").is_some());
        assert_eq!(view.read_with(vcx, |v, _| v.menu_open_for().cloned()), None);
        assert!(src.read_with(vcx, |s, _| s.jumps.is_empty()));
    }

    #[gpui::test]
    fn enter_on_a_calendar_day_jumps_once(cx: &mut TestAppContext) {
        let (src, view, _, vcx) = selected(cx);
        open_date_menu(vcx);
        focus_named(vcx, |name| {
            name.contains("Jan") && name.split([' ', ',']).any(|w| w == "5")
        });
        enter(vcx);
        assert_eq!(src.read_with(vcx, |s, _| s.jumps.len()), 1);
        assert_eq!(view.read_with(vcx, |v, _| v.menu_open_for().cloned()), None);
        assert_eq!(view.read_with(vcx, |v, _| v.date_menu_view()), None);
    }
}

/// Enter on a focused button inside the conversation, with a message selected:
/// it presses that button once and never opens the message's actions.
mod enter_on_buttons {
    use super::*;
    use crate::common::{bind_shipped_enter, focus_named, press_enter};

    type View = Entity<Timeline<Src>>;

    /// Selects the first message, the timeline focused, as after arrowing to it.
    fn select_first(view: &View, vcx: &mut gpui::VisualTestContext) {
        bind_shipped_enter(vcx);
        let id = MessageId {
            conversation: cid("C1"),
            ts: domain::test_support::ts("1000000.000001"),
        };
        vcx.update(|w, cx| w.focus(&view.read(cx).focus_handle(cx), cx));
        view.update(vcx, |t, cx| t.select(Some(id), cx));
        vcx.run_until_parked();
    }

    fn no_menu(view: &View, vcx: &mut gpui::VisualTestContext) {
        assert_eq!(view.read_with(vcx, |v, _| v.menu_open_for().cloned()), None);
    }

    fn opened_threads(
        view: &View,
        vcx: &mut gpui::VisualTestContext,
    ) -> std::rc::Rc<std::cell::RefCell<Vec<MessageId>>> {
        let opened = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
        let seen = opened.clone();
        vcx.update(|_, cx| {
            cx.subscribe(view, move |_, event: &components::TimelineEvent, _| {
                if let components::TimelineEvent::OpenThread(root) = event {
                    seen.borrow_mut().push(root.clone());
                }
            })
            .detach();
        });
        opened
    }

    #[gpui::test]
    fn enter_on_the_thread_summary_opens_the_thread_once(cx: &mut TestAppContext) {
        let mut ms = n_msgs(3);
        ms[1].reply_count = 2;
        ms[1].latest_reply = Some(domain::MessageTs(Arc::from("1000700.000000")));
        let (_src, view, vcx) = setup(cx, ms, false, every_capability());
        select_first(&view, vcx);
        let opened = opened_threads(&view, vcx);
        focus_named(vcx, |name| name.contains("repl"));
        press_enter(vcx);
        assert_eq!(opened.borrow().len(), 1);
        no_menu(&view, vcx);
    }

    #[gpui::test]
    fn enter_on_also_sent_to_the_channel_opens_the_thread_once(cx: &mut TestAppContext) {
        let mut ms = n_msgs(3);
        ms[1].thread_root = Some(domain::MessageTs(Arc::from("999000.000001")));
        ms[1].broadcast = true;
        let (_src, view, vcx) = setup(cx, ms, false, every_capability());
        select_first(&view, vcx);
        let opened = opened_threads(&view, vcx);
        assert!(vcx.debug_bounds("thread-broadcast-context").is_some());
        focus_named(vcx, |name| name.contains("thread"));
        press_enter(vcx);
        assert_eq!(opened.borrow().len(), 1);
        no_menu(&view, vcx);
    }

    #[gpui::test]
    fn enter_on_the_day_pill_opens_the_date_menu(cx: &mut TestAppContext) {
        let (_src, view, vcx) = setup(cx, n_msgs(3), false, every_capability());
        select_first(&view, vcx);
        focus_named(vcx, |name| name == "Jump to a date");
        press_enter(vcx);
        assert!(vcx.debug_bounds("timeline-date-menu").is_some());
        no_menu(&view, vcx);
    }

    #[gpui::test]
    fn enter_on_a_hover_bar_button_runs_it_once(cx: &mut TestAppContext) {
        let (_src, view, vcx) = setup(cx, n_msgs(3), false, every_capability());
        select_first(&view, vcx);
        let opened = opened_threads(&view, vcx);
        let row = vcx
            .debug_bounds("timeline-row-1000000.000001")
            .expect("the first row");
        vcx.simulate_mouse_move(row.center(), None, gpui::Modifiers::none());
        common::rest(vcx);
        assert!(vcx.debug_bounds("message-hover-ReplyInThread").is_some());
        focus_named(vcx, |name| name == "Reply in thread");
        press_enter(vcx);
        assert_eq!(opened.borrow().len(), 1);
        no_menu(&view, vcx);
    }

    #[gpui::test]
    fn enter_on_the_intro_buttons_runs_them_once(cx: &mut TestAppContext) {
        let (src, view, vcx) = setup_in(cx, n_msgs(3), false, all_caps(), Some(direct_c1()));
        select_first(&view, vcx);
        let label = domain::timeline::IntroAction::Profile
            .label(&common::en())
            .into_owned();
        focus_named(vcx, |name| name == label);
        press_enter(vcx);
        assert_eq!(src.read_with(vcx, |s, _| s.profiles.clone()), [uid("u2")]);
        no_menu(&view, vcx);
    }

    #[gpui::test]
    fn enter_on_a_channel_intro_card_runs_it_once(cx: &mut TestAppContext) {
        let mut c = domain::test_support::conv("C1", "brand-assets");
        c.kind = domain::ConversationKind::Channel;
        let (_src, view, vcx) = setup_in(cx, Vec::new(), false, all_caps(), Some(c));
        let adds = std::rc::Rc::new(std::cell::Cell::new(0));
        let add: components::ChannelIntroAction = {
            let adds = adds.clone();
            std::rc::Rc::new(move |_, _| adds.set(adds.get() + 1))
        };
        view.update(vcx, |t, cx| {
            t.set_channel_intro_actions(
                components::ChannelIntroActions {
                    add_people: Some(add),
                    set_topic: None,
                },
                cx,
            )
        });
        select_first(&view, vcx);
        let label = domain::timeline::IntroAction::AddPeople
            .label(&common::en())
            .into_owned();
        focus_named(vcx, |name| name == label);
        press_enter(vcx);
        assert_eq!(adds.get(), 1);
        no_menu(&view, vcx);
    }

    #[gpui::test]
    fn enter_on_load_retry_retries_once(cx: &mut TestAppContext) {
        let (src, view, vcx) = setup(cx, n_msgs(3), false, all_caps());
        select_first(&view, vcx);
        unload(&src, vcx, true);
        let label = domain::timeline::retry_text(&common::en()).into_owned();
        focus_named(vcx, |name| name == label);
        press_enter(vcx);
        assert_eq!(src.read_with(vcx, |s, _| s.history_retries.len()), 1);
        no_menu(&view, vcx);
    }

    #[gpui::test]
    fn enter_on_a_failed_send_button_retries(cx: &mut TestAppContext) {
        let mut ms = n_msgs(2);
        let mut failed = m("1002000.000001", "u1");
        failed.state = DeliveryState::Failed("no".into());
        failed.client_msg_id = Some(domain::ClientMsgId(Arc::from("c1")));
        let selector = "message-failed-retry-1002000.000001";
        ms.push(failed);
        let (src, view, vcx) = setup(cx, ms, false, all_caps());
        select_first(&view, vcx);
        let retry = vcx.debug_bounds(selector).expect("the retry button");
        // The strip's buttons have no accessible name to walk to; a click
        // runs one retry and leaves the keyboard on the button.
        vcx.simulate_click(retry.center(), gpui::Modifiers::none());
        vcx.run_until_parked();
        assert_eq!(src.read_with(vcx, |s, _| s.retries.len()), 1);
        press_enter(vcx);
        assert_eq!(src.read_with(vcx, |s, _| s.retries.len()), 2);
        no_menu(&view, vcx);
    }
}
