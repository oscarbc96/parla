//! Live call awareness: sidebar marks, the bar above the timeline and call cards.
use crate::common;

use std::collections::HashSet;
use std::sync::Arc;
use std::time::Duration;

use components::{
    CallAction, LiveCallBar, LiveCallHere, LiveCallSource, Node, RichColors, RichTextCx,
    SidebarRow, TimelineSource, build_nodes, build_rows,
};
use domain::test_support::{cid, conv, member, mid, uid};
use domain::{
    Block, CallCard, CallKind, Capabilities, ConversationId, LiveCall, LiveCallId, Member,
    MessageWindow, RichText, UserId, WorkspaceState,
};
use gpui::{
    App, AppContext as _, Entity, IntoElement, ParentElement as _, Styled as _, TestAppContext,
    div, prelude::*,
};
use jiff::Timestamp;
use settings::{SidebarSettings, WorkspaceKey};

const NOW: i64 = 1_700_000_000;

fn live_call(c: &str, who: &[&str], started: i64) -> LiveCall {
    LiveCall {
        id: LiveCallId(Arc::from(format!("H-{c}"))),
        conversation: cid(c),
        participants: who.iter().map(|u| uid(u)).collect::<Vec<_>>().into(),
        started,
        created_by: who.first().map(|u| uid(u)),
        is_dm: false,
        webinar: None,
        thread: None,
        invited: Vec::new().into(),
        declined: Vec::new().into(),
    }
}

fn state() -> WorkspaceState {
    let mut s = WorkspaceState::new(WorkspaceKey::new("fake", "w1"), 1000);
    s.self_user = Some(uid("u1"));
    for (id, name) in [
        ("u1", "Alice"),
        ("u2", "Bob"),
        ("u3", "Carol"),
        ("u4", "Dan"),
        ("u5", "Eve"),
        ("u6", "Frank"),
        ("u7", "Grace"),
    ] {
        s.members.insert(uid(id), member(id, name));
    }
    s
}

// sidebar

#[test]
fn sidebar_shows_live_call_count() {
    let mut s = state();
    let (a, b) = (conv("C1", "general"), conv("C2", "random"));
    s.conversations.insert(a.id.clone(), a);
    s.conversations.insert(b.id.clone(), b);
    s.live_calls
        .insert(cid("C1"), live_call("C1", &["u2", "u3", "u4"], NOW));
    let rows = build_rows(
        &s,
        None,
        &SidebarSettings::default(),
        &HashSet::new(),
        &common::en(),
    );
    let of = |id: &str| {
        rows.iter().find_map(|r| match r {
            SidebarRow::Conversation {
                id: i, live_call, ..
            } if &*i.0 == id => Some(*live_call),
            _ => None,
        })
    };
    assert_eq!(of("C1"), Some(Some(3)));
    assert_eq!(of("C2"), Some(None));
}

// bar

struct Src {
    state: WorkspaceState,
    joined: Vec<ConversationId>,
    start_ok: bool,
    in_pill: bool,
}

impl LiveCallSource for Src {
    fn live_call(&self, c: &ConversationId) -> Option<&LiveCall> {
        self.state.live_calls.get(c)
    }
    fn self_user(&self) -> Option<&UserId> {
        self.state.self_user.as_ref()
    }
    fn member(&self, u: &UserId) -> Option<&Member> {
        self.state.members.get(u)
    }
    fn join_live_call(&mut self, c: ConversationId, _: &mut App) {
        self.joined.push(c);
    }
    fn can_start_live_call(&self) -> bool {
        self.start_ok
    }
    fn call_in_pill(&self, _: &ConversationId, _: &App) -> bool {
        self.in_pill
    }
}

fn setup(cx: &mut TestAppContext, h: Option<LiveCall>) -> Entity<Src> {
    cx.update(|cx| {
        themes::init_default(cx);
        components::init(cx);
        cx.set_global(components::NowGlobal(Arc::new(domain::FixedNow(
            Timestamp::from_second(NOW).unwrap(),
        ))));
    });
    let mut state = state();
    if let Some(h) = h {
        state.live_calls.insert(h.conversation.clone(), h);
    }
    cx.new(|_| Src {
        state,
        joined: vec![],
        start_ok: false,
        in_pill: false,
    })
}

#[gpui::test]
fn bar_lists_participants_and_join(cx: &mut TestAppContext) {
    let s = setup(
        cx,
        Some(live_call(
            "C1",
            &["u2", "u3", "u4", "u5", "u6", "u7"],
            NOW - 12 * 60,
        )),
    );
    let s2 = s.clone();
    let (bar, vcx) = cx.add_window_view(move |_, cx| LiveCallBar::new(s2, cid("C1"), cx));
    let v = vcx.update(|_, cx| bar.read(cx).view(cx)).expect("live");
    assert_eq!(v.avatars.len(), 5);
    assert_eq!(v.more, 1);
    assert_eq!(v.started, "Started 12 min ago");
    assert!(v.can_join);
    bar.update(vcx, |b, cx| b.join(cx));
    s.read_with(vcx, |s, _| assert_eq!(s.joined, [cid("C1")]));
}

#[gpui::test]
fn bar_hides_join_when_self_in(cx: &mut TestAppContext) {
    let s = setup(cx, Some(live_call("C1", &["u1", "u2"], NOW - 60)));
    let s2 = s.clone();
    let (bar, vcx) = cx.add_window_view(move |_, cx| LiveCallBar::new(s2, cid("C1"), cx));
    let v = vcx.update(|_, cx| bar.read(cx).view(cx)).expect("live");
    assert!(!v.can_join);
    assert_eq!(
        v.note.as_deref(),
        Some("You are in this call on another device")
    );
    // A join the user cannot make does nothing.
    bar.update(vcx, |b, cx| b.join(cx));
    s.read_with(vcx, |s, _| assert!(s.joined.is_empty()));
}

/// The header's Live call button asks the bar's own check: Join where a live call runs
/// and the user is not in it, nothing when they are, Start only where the
/// provider can.
#[gpui::test]
fn header_live_call_follows_the_bars_own_check(cx: &mut TestAppContext) {
    use components::{LiveCallAction, live_call_action};
    let live = setup(cx, Some(live_call("C1", &["u2", "u3"], NOW - 60)));
    cx.update(|cx| {
        assert_eq!(
            live_call_action(live.read(cx), &cid("C1"), cx),
            Some(LiveCallAction::Join)
        );
    });
    let mine = setup(cx, Some(live_call("C1", &["u1", "u2"], NOW - 60)));
    cx.update(|cx| assert_eq!(live_call_action(mine.read(cx), &cid("C1"), cx), None));
    // No live call here and the provider cannot start one: no button.
    let none = setup(cx, None);
    cx.update(|cx| assert_eq!(live_call_action(none.read(cx), &cid("C1"), cx), None));
    // Another conversation's live call does not offer a join here.
    cx.update(|cx| assert_eq!(live_call_action(live.read(cx), &cid("C2"), cx), None));
}

#[gpui::test]
fn no_live_call_no_bar(cx: &mut TestAppContext) {
    let s = setup(cx, None);
    let (bar, vcx) = cx.add_window_view(move |_, cx| LiveCallBar::new(s, cid("C1"), cx));
    assert!(vcx.update(|_, cx| bar.read(cx).view(cx)).is_none());
}

/// The bar above the timeline and a marker under it, to measure what the bar
/// takes.
struct Column(Entity<LiveCallBar<Src>>);

impl gpui::Render for Column {
    fn render(&mut self, _: &mut gpui::Window, _: &mut gpui::Context<Self>) -> impl IntoElement {
        div()
            .flex()
            .flex_col()
            .size_full()
            .child(self.0.clone())
            .child(
                div()
                    .debug_selector(|| "below-bar".into())
                    .h(gpui::px(10.0)),
            )
    }
}

fn column(s: Entity<Src>, cx: &mut TestAppContext) -> &mut gpui::VisualTestContext {
    let (_, vcx) = cx.add_window_view(move |_, cx| {
        let bar = cx.new(|cx| LiveCallBar::new(s, cid("C1"), cx));
        Column(bar)
    });
    vcx.run_until_parked();
    vcx
}

/// No live call runs, even where one could be started: the bar draws nothing and
/// takes no height (starting one is the header's Live call button).
#[gpui::test]
fn idle_bar_draws_nothing_even_when_a_live_call_could_start(cx: &mut TestAppContext) {
    let s = setup(cx, None);
    s.update(cx, |s, _| s.start_ok = true);
    let vcx = column(s, cx);
    assert!(
        vcx.debug_bounds("live-call-bar-idle").is_none(),
        "no Start row"
    );
    assert!(
        vcx.debug_bounds("live-call-start").is_none(),
        "no Start button"
    );
    assert!(vcx.debug_bounds("live-call-bar").is_none());
    let below = vcx.debug_bounds("below-bar").expect("marker");
    assert_eq!(below.origin.y, gpui::px(0.0), "no height reserved");
}

/// A live call here: the awareness bar with Join, whatever Start would do.
#[gpui::test]
fn live_call_draws_the_awareness_bar_with_join(cx: &mut TestAppContext) {
    let s = setup(cx, Some(live_call("C1", &["u2", "u3"], NOW - 12 * 60)));
    s.update(cx, |s, _| s.start_ok = true);
    let vcx = column(s, cx);
    assert!(vcx.debug_bounds("live-call-bar").is_some(), "awareness bar");
    assert!(vcx.debug_bounds("live-call-join").is_some(), "Join");
    assert!(vcx.debug_bounds("live-call-start").is_none());
    let below = vcx.debug_bounds("below-bar").expect("marker");
    assert!(below.origin.y > gpui::px(0.0), "the bar takes its row");
}

/// The call this user is in shows in the pill alone: nothing sits above the
/// timeline.
#[gpui::test]
fn the_call_in_the_pill_draws_no_strip(cx: &mut TestAppContext) {
    let s = setup(cx, Some(live_call("C1", &["u2", "u3"], NOW - 12 * 60)));
    s.update(cx, |s, _| s.in_pill = true);
    let vcx = column(s, cx);
    assert!(vcx.debug_bounds("live-call-bar").is_none());
    let below = vcx.debug_bounds("below-bar").expect("marker");
    assert_eq!(below.origin.y, gpui::px(0.0), "no height reserved");
}

#[gpui::test]
fn duration_timer_only_while_painted(cx: &mut TestAppContext) {
    let s = setup(cx, Some(live_call("C1", &["u2"], NOW - 12 * 60)));
    let s2 = s.clone();
    let (bar, vcx) = cx.add_window_view(move |_, cx| LiveCallBar::new(s2, cid("C1"), cx));
    vcx.run_until_parked();
    // Painted with a live call: exactly one one-shot timer.
    assert!(bar.read_with(vcx, |b, _| b.timer_armed()));
    // It re-arms after each minute, never accumulates.
    vcx.executor().advance_clock(Duration::from_secs(61));
    vcx.run_until_parked();
    assert!(bar.read_with(vcx, |b, _| b.timer_armed()));
    // The live call ends: the next paint drops the timer.
    s.update(vcx, |s, _| {
        s.state.live_calls.clear();
    });
    bar.update(vcx, |_, cx| cx.notify());
    vcx.run_until_parked();
    assert!(!bar.read_with(vcx, |b, _| b.timer_armed()));
}

// call cards

struct Tl {
    state: WorkspaceState,
    caps: Capabilities,
    live: bool,
    here: LiveCallHere,
}

impl TimelineSource for Tl {
    fn window(&self, c: &ConversationId) -> Option<&MessageWindow> {
        self.state.windows.get(c)
    }
    fn member(&self, u: &UserId) -> Option<&Member> {
        self.state.members.get(u)
    }
    fn self_user(&self) -> Option<&UserId> {
        self.state.self_user.as_ref()
    }
    fn capabilities(&self) -> &Capabilities {
        &self.caps
    }
    fn load_older(&mut self, _: ConversationId, _: &mut App) {}
    fn edit(&mut self, _: domain::MessageId, _: String, _: &mut App) {}
    fn delete(&mut self, _: domain::MessageId, _: &mut App) {}
    fn react(&mut self, _: domain::MessageId, _: domain::EmojiRef, _: bool, _: &mut App) {}
    fn custom_emoji(&self) -> Vec<domain::CustomEmoji> {
        Vec::new()
    }
    fn has_live_call(&self, _: &ConversationId) -> bool {
        self.live
    }
    fn live_call_here(&self, _: &ConversationId) -> LiveCallHere {
        self.here
    }
    fn conversation(&self, id: &ConversationId) -> Option<&domain::Conversation> {
        self.state.conversations.get(id)
    }
}

fn tl(live: bool) -> Tl {
    let mut state = state();
    let general = conv("C1", "general");
    state.conversations.insert(general.id.clone(), general);
    Tl {
        state,
        caps: Capabilities::default(),
        live,
        here: LiveCallHere::Out,
    }
}

fn nodes(s: &Tl, card: CallCard) -> Vec<components::CallNode> {
    let mut cx = RichTextCx::new(
        s,
        RichColors::default(),
        Arc::new(common::en()),
        jiff::tz::TimeZone::UTC,
    );
    cx.tz = jiff::tz::TimeZone::UTC;
    cx.message = Some(mid("C1", "1000.000001"));
    build_nodes(
        &RichText {
            blocks: Arc::from(vec![Block::Call(card)]),
        },
        &cx,
    )
    .iter()
    .map(|n| match n {
        Node::Call(card) => components::call_node(card, &cx),
        n => panic!("not a call: {n:?}"),
    })
    .collect()
}

fn card(kind: CallKind, ended: Option<i64>) -> CallCard {
    CallCard {
        kind,
        title: None,
        join_url: None,
        started: Some(NOW - 600),
        ended,
        participants: Arc::from([uid("u2"), uid("u3")]),
        created_by: None,
    }
}

#[test]
fn live_and_ended_live_call_cards() {
    let live = nodes(&tl(true), card(CallKind::Live, None));
    let c = &live[0];
    // The board's live card: "Call in #general", a LIVE pill, who is here.
    assert_eq!(c.heading, "Call in #general");
    assert_eq!(c.pill.as_deref(), Some("LIVE"));
    assert_eq!(c.detail, "2 here");
    assert!(c.live_call && c.live);
    assert_eq!(c.people, ["Bob", "Carol"]);
    assert_eq!(c.more, None);
    let (label, action) = c.join.clone().expect("join while live");
    assert_eq!(label, "Join");
    assert_eq!(action, CallAction::JoinLiveCall(cid("C1")));

    // Ended: "Call ended", how long it lasted and how many joined, no Join.
    let ended = nodes(&tl(false), card(CallKind::Live, Some(NOW - 600 + 15 * 60)));
    let c = &ended[0];
    assert_eq!(c.heading, "Call ended");
    assert_eq!(c.pill, None);
    assert_eq!(c.detail, "Lasted 15 min \u{b7} 2 people joined");
    assert!(c.join.is_none());

    // A card that never recorded an end, for a live call that is gone: no Join,
    // no claim that it is live.
    let stale = nodes(&tl(false), card(CallKind::Live, None));
    let c = &stale[0];
    assert_eq!(c.heading, "Call ended");
    assert_eq!(c.detail, "2 people joined");
    assert_eq!(c.pill, None);
    assert!(c.join.is_none());
}

#[test]
fn the_card_of_the_call_you_are_in_opens_it_instead_of_joining() {
    let mut s = tl(true);
    s.here = LiveCallHere::Window;
    let c = &nodes(&s, card(CallKind::Live, None))[0];
    assert_eq!(c.heading, "Call in #general");
    assert_eq!(c.pill.as_deref(), Some("IN CALL"));
    assert!(c.live, "the call is still live");
    // The wider pill and button take the avatars' room, so the channel's name
    // stays readable in a narrow window; the detail line has the count.
    assert!(c.people.is_empty() && c.more.is_none());
    assert_eq!(c.detail, "2 here");
    assert_eq!(
        c.join,
        Some(("Open".into(), CallAction::OpenLiveCall(cid("C1"))))
    );

    // A call without video has no window: no button that does nothing.
    s.here = LiveCallHere::Audio;
    let c = &nodes(&s, card(CallKind::Live, None))[0];
    assert_eq!(c.pill.as_deref(), Some("IN CALL"));
    assert_eq!(c.join, None);

    // An older, ended card of the same conversation stays ended.
    s.here = LiveCallHere::Window;
    let c = &nodes(&s, card(CallKind::Live, Some(NOW)))[0];
    assert_eq!((c.pill.clone(), c.join.clone()), (None, None));
}

#[test]
fn a_live_call_card_shows_three_avatars_then_more() {
    let mut c = card(CallKind::Live, Some(NOW));
    c.participants = Arc::from([uid("u2"), uid("u3"), uid("u4"), uid("u5"), uid("u6")]);
    let n = nodes(&tl(false), c);
    let c = &n[0];
    assert_eq!(c.people.len(), 5);
    assert_eq!(components::call_card::MAX_CARD_AVATARS, 3);
    assert_eq!(c.more.as_deref(), Some("+2"));
    assert_eq!(c.detail, "Lasted 10 min \u{b7} 5 people joined");
}

#[test]
fn a_direct_message_live_call_card_is_just_live_call() {
    let mut s = tl(true);
    s.state.conversations.clear();
    let n = nodes(&s, card(CallKind::Live, None));
    let c = &n[0];
    assert_eq!(c.heading, "Call");
}

#[test]
fn live_call_card_names_the_creator_not_the_sender() {
    // `cx.message` is a message by someone else; the card's creator is Bob.
    let mut c = card(CallKind::Live, None);
    c.created_by = Some(uid("u2"));
    let n = nodes(&tl(true), c);
    let c = &n[0];
    assert_eq!(c.detail, "Started by Bob \u{b7} 2 here");
    let n = nodes(&tl(true), card(CallKind::Live, None));
    let c = &n[0];
    assert_eq!(c.detail, "2 here");
}

#[test]
fn external_call_card_opens_externally() {
    let mut ext = card(
        CallKind::External {
            provider: Arc::from("Meetly"),
        },
        None,
    );
    ext.title = Some(Arc::from("Weekly sync"));
    ext.join_url = Some(Arc::from("https://meet.example.com/abc"));
    let n = nodes(&tl(false), ext.clone());
    let c = &n[0];
    assert_eq!(c.heading, "Weekly sync");
    assert_eq!(c.detail, "Meetly");
    assert!(!c.live_call);
    assert_eq!(c.pill, None);
    let (label, action) = c.join.clone().expect("join");
    assert_eq!(label, "Join");
    assert_eq!(
        action,
        CallAction::OpenUrl("https://meet.example.com/abc".into())
    );

    // Only safe links open; anything else gets no button.
    ext.join_url = Some(Arc::from("javascript:alert(1)"));
    let n = nodes(&tl(false), ext);
    let c = &n[0];
    assert!(c.join.is_none());
}

// incoming ring

struct RingHost;

impl gpui::Render for RingHost {
    fn render(
        &mut self,
        _: &mut gpui::Window,
        cx: &mut gpui::Context<Self>,
    ) -> impl gpui::IntoElement {
        let data = components::RingBannerData {
            caller: "Ada Lovelace".into(),
        };
        components::ring_banner(&data, |_, _, _| {}, |_, _, _| {}, cx)
    }
}

/// The board's ring: the caller's avatar with the presence rings, "… is
/// calling you" over a "Live call · ringing" line, a round icon-only Decline
/// and Join.
#[gpui::test]
fn the_ring_banner_has_a_round_decline_and_a_detail_line(cx: &mut TestAppContext) {
    cx.update(|cx| {
        themes::init_default(cx);
        components::init(cx);
    });
    let (_v, vcx) = cx.add_window_view(|_, _| RingHost);
    vcx.run_until_parked();
    vcx.update(|window, cx| window.draw(cx).clear(cx));
    let decline = vcx.debug_bounds("ring-decline").expect("decline");
    assert_eq!(decline.size.width, themes::metrics::SPACE_10);
    assert_eq!(
        decline.size.height,
        themes::metrics::SPACE_10,
        "a 40 px circle"
    );
    let avatar = vcx.debug_bounds("ring-avatar").expect("avatar");
    assert_eq!(avatar.size.width, themes::metrics::LAYOUT_AVATAR_RING);
    let title = vcx.debug_bounds("ring-title").expect("title");
    let detail = vcx.debug_bounds("ring-detail").expect("detail line");
    assert!(
        detail.origin.y > title.origin.y,
        "the detail sits under the title"
    );
    let join = vcx.debug_bounds("ring-join").expect("join");
    assert_eq!(join.size.height, themes::metrics::SPACE_10);
    assert!(decline.origin.x < join.origin.x);
    let l = common::en();
    assert_eq!(
        t_en(&l, "ring-banner-text", "Ada Lovelace"),
        "Ada Lovelace is calling you"
    );
}

fn t_en(l: &i18n::Localizer, id: &str, caller: &str) -> String {
    let mut args = i18n::FluentArgs::new();
    args.set("caller", i18n::Arg::from(caller).to_value());
    l.format("components", id, Some(&args)).into_owned()
}
