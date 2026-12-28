use crate::common;
use crate::common::{Mode, assert_hello};

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;

use components::{
    ActivityRow, AggregateEntry, AggregateEvent, AggregateKind, AggregateSource, AggregateTarget,
    AggregateView, LaterItem, MentionItem, MentionLine, Preview, PreviewLine, ScheduledItem,
    SendLaterConfig, UnreadItem, WorkspaceTag,
};
use domain::test_support::{cid, ts};
use domain::{FixedNow, LocalScheduleState, MessageId, ScheduleId};
use gpui::{App, AppContext as _, Entity, TestAppContext, VisualTestContext};
use jiff::Timestamp;
use jiff::tz::TimeZone;
use settings::{Clock, WorkspaceKey};

/// 2026-11-15 10:00:00 UTC.
const NOW: i64 = 1_794_736_800;

fn tag(id: &str, name: &str) -> WorkspaceTag {
    WorkspaceTag {
        key: WorkspaceKey::new("fake", id),
        name: name.to_string().into(),
        accent: None,
    }
}

fn unread(ws: &str, name: &str, c: &str, mentions: u32, latest: &str) -> UnreadItem {
    UnreadItem {
        workspace: tag(ws, name),
        conversation: cid(c),
        label: format!("#{c}").into(),
        kind: domain::ConversationKind::Channel,
        muted: false,
        unread: true,
        mentions,
        latest: Some(ts(latest)),
        last_read: None,
    }
}

#[derive(Default)]
struct Src {
    unreads: Vec<UnreadItem>,
    mentions: Vec<MentionItem>,
    scheduled: Vec<ScheduledItem>,
    marked: u32,
    marked_one: Vec<(WorkspaceKey, domain::ConversationId, domain::MessageTs)>,
    previews: std::collections::HashMap<domain::ConversationId, Vec<PreviewLine>>,
    preview_reads: std::cell::Cell<u32>,
    later: Vec<LaterItem>,
    later_loads: u32,
    has_activity: bool,
    activity: Vec<ActivityRow>,
    activity_loads: u32,
    activity_marked: Vec<(WorkspaceKey, Arc<str>)>,
    counts: std::collections::HashMap<domain::ConversationId, domain::HeldUnread>,
}

impl AggregateSource for Src {
    fn unreads(&self, _: &App) -> Vec<UnreadItem> {
        self.unreads.clone()
    }
    fn mentions(&self, _: &App) -> Vec<MentionItem> {
        self.mentions.clone()
    }
    fn scheduled(&self, _: &App) -> Vec<ScheduledItem> {
        self.scheduled.clone()
    }
    fn mark_all_read(&mut self, _: &mut App) {
        self.marked += 1;
    }
    fn mark_read(
        &mut self,
        workspace: &WorkspaceKey,
        c: &domain::ConversationId,
        latest: domain::MessageTs,
        _: &mut App,
    ) {
        self.marked_one.push((workspace.clone(), c.clone(), latest));
    }
    fn previews(&self, _: &WorkspaceKey, c: &domain::ConversationId, _: &App) -> Vec<PreviewLine> {
        self.preview_reads.set(self.preview_reads.get() + 1);
        self.previews.get(c).cloned().unwrap_or_default()
    }
    fn unread_count(
        &self,
        _: &WorkspaceKey,
        c: &domain::ConversationId,
        _: &App,
    ) -> Option<domain::HeldUnread> {
        self.counts.get(c).copied()
    }
    fn later(&self, _: &App) -> Vec<LaterItem> {
        self.later.clone()
    }
    fn load_later(&mut self, _: &mut App) {
        self.later_loads += 1;
    }
    fn has_activity(&self, _: &App) -> bool {
        self.has_activity
    }
    fn activity(&self, _: &App) -> Vec<ActivityRow> {
        self.activity.clone()
    }
    fn load_activity(&mut self, _: &mut App) {
        self.activity_loads += 1;
    }
    fn mark_activity_read(&mut self, workspace: &WorkspaceKey, key: &Arc<str>, _: &mut App) {
        self.activity_marked.push((workspace.clone(), key.clone()));
    }
    fn config(&self, _: &App) -> SendLaterConfig {
        SendLaterConfig {
            presets: vec![],
            zone: TimeZone::get("Europe/Madrid").expect("tz"),
            clock: Clock::H24,
            server: true,
        }
    }
}

type Events = Rc<RefCell<Vec<AggregateEvent>>>;

fn setup(
    cx: &mut TestAppContext,
    kind: AggregateKind,
    src: Src,
) -> (
    Entity<Src>,
    Entity<AggregateView<Src>>,
    Events,
    &mut VisualTestContext,
) {
    cx.update(|cx| {
        themes::init_default(cx);
        components::init(cx);
        components::set_now(cx, Arc::new(FixedNow(Timestamp::from_second(NOW).unwrap())));
    });
    let src = cx.new(|_| src);
    let s = src.clone();
    let (view, vcx) = cx.add_window_view(move |_w, cx| AggregateView::new(kind, s, cx));
    let events: Events = Rc::default();
    let sink = events.clone();
    vcx.update(|_, cx| {
        cx.subscribe(&view, move |_, e: &AggregateEvent, _| {
            sink.borrow_mut().push(e.clone())
        })
        .detach();
    });
    (src, view, events, vcx)
}

fn entries(v: &Entity<AggregateView<Src>>, cx: &mut VisualTestContext) -> Vec<AggregateEntry> {
    v.read_with(cx, |v, cx| v.entries(cx))
}

#[gpui::test]
fn unreads_from_three_workspaces_ordered(cx: &mut TestAppContext) {
    let src = Src {
        unreads: vec![
            unread("w2", "Beta", "C2", 3, "9.000001"),
            unread("w1", "Alpha", "C1", 0, "8.000001"),
            unread("w3", "Gamma", "C3", 0, "2.000001"),
        ],
        ..Default::default()
    };
    let (_s, v, _e, vcx) = setup(cx, AggregateKind::Unreads, src);
    let got = entries(&v, vcx);
    let names: Vec<&str> = got.iter().map(|e| &*e.workspace.name).collect();
    assert_eq!(names, ["Beta", "Alpha", "Gamma"], "source order is kept");
    assert_eq!(got[0].title, "#C2");
    assert_eq!(got[0].mentions, 3);
    assert_eq!(
        got[1].target,
        AggregateTarget::Conversation(cid("C1")),
        "an unread row opens the conversation"
    );
    vcx.run_until_parked();
    for i in 0..got.len() {
        let sel: &'static str = Box::leak(format!("aggregate-row-{i}").into_boxed_str());
        assert!(vcx.debug_bounds(sel).is_some(), "{sel} is drawn");
    }
}

#[gpui::test]
fn row_opens_in_its_workspace(cx: &mut TestAppContext) {
    let src = Src {
        unreads: vec![
            unread("w1", "Alpha", "C1", 0, "8.000001"),
            unread("w2", "Beta", "C2", 0, "7.000001"),
        ],
        ..Default::default()
    };
    let (_s, v, events, vcx) = setup(cx, AggregateKind::Unreads, src);
    v.update(vcx, |v, cx| v.open(1, cx));
    assert_eq!(
        *events.borrow(),
        [AggregateEvent::Open {
            workspace: WorkspaceKey::new("fake", "w2"),
            target: AggregateTarget::Conversation(cid("C2")),
        }]
    );
}

#[gpui::test]
fn mentions_show_held_messages(cx: &mut TestAppContext) {
    let id = |t: &str| MessageId {
        conversation: cid("C1"),
        ts: ts(t),
    };
    let src = Src {
        mentions: vec![MentionItem {
            row: unread("w1", "Alpha", "C1", 2, "4.000001"),
            messages: vec![
                MentionLine {
                    id: id("4.000001"),
                    author: "Ana".into(),
                    text: "ping @me please".into(),
                },
                MentionLine {
                    id: id("2.000001"),
                    author: "Ben".into(),
                    text: "and again".into(),
                },
            ],
        }],
        ..Default::default()
    };
    let (_s, v, events, vcx) = setup(cx, AggregateKind::Mentions, src);
    let got = entries(&v, vcx);
    assert_eq!(got.len(), 1);
    assert_eq!(got[0].lines.len(), 2);
    assert!(got[0].lines[0].contains("Ana") && got[0].lines[0].contains("ping @me please"));
    assert_eq!(got[0].tag, None);
    assert_eq!(got[0].target, AggregateTarget::Message(id("4.000001")));
    v.update(vcx, |v, cx| v.open(0, cx));
    assert!(matches!(
        &events.borrow()[0],
        AggregateEvent::Open {
            target: AggregateTarget::Message(_),
            ..
        }
    ));
}

#[gpui::test]
fn lean_workspace_row_says_open_to_load(cx: &mut TestAppContext) {
    let src = Src {
        mentions: vec![MentionItem {
            row: unread("w2", "Beta", "C9", 4, "4.000001"),
            messages: vec![],
        }],
        ..Default::default()
    };
    let (_s, v, _e, vcx) = setup(cx, AggregateKind::Mentions, src);
    let got = entries(&v, vcx);
    assert_eq!(got[0].mentions, 4);
    assert_eq!(got[0].tag.as_deref(), Some("open to load"));
    assert_eq!(got[0].target, AggregateTarget::Conversation(cid("C9")));
}

fn sched(ws: &str, name: &str, id: &str, at: i64, local: bool) -> ScheduledItem {
    ScheduledItem {
        workspace: tag(ws, name),
        id: ScheduleId(Arc::from(id)),
        conversation: "#general".into(),
        text: format!("text {id}").into(),
        post_at: at,
        local,
        state: local.then_some(LocalScheduleState::Pending),
    }
}

#[gpui::test]
fn scheduled_merged_by_time_with_local_tag(cx: &mut TestAppContext) {
    let src = Src {
        scheduled: vec![
            sched("w1", "Alpha", "a", NOW + 100, false),
            sched("w2", "Beta", "b", NOW + 200, true),
            sched("w1", "Alpha", "c", NOW + 300, false),
        ],
        ..Default::default()
    };
    let (_s, v, events, vcx) = setup(cx, AggregateKind::Scheduled, src);
    let got = entries(&v, vcx);
    let names: Vec<&str> = got.iter().map(|e| &*e.workspace.name).collect();
    assert_eq!(names, ["Alpha", "Beta", "Alpha"]);
    assert_eq!(got[0].tag, None);
    assert_eq!(got[1].tag.as_deref(), Some("local, needs app open"));
    assert!(got[1].lines.iter().any(|l| l.contains("text b")));
    v.update(vcx, |v, cx| v.open(1, cx));
    assert_eq!(
        events.borrow()[0],
        AggregateEvent::Open {
            workspace: WorkspaceKey::new("fake", "w2"),
            target: AggregateTarget::Schedule(ScheduleId(Arc::from("b"))),
        }
    );
}

#[gpui::test]
fn mark_all_read_confirms(cx: &mut TestAppContext) {
    let src = Src {
        unreads: vec![unread("w1", "Alpha", "C1", 0, "8.000001")],
        ..Default::default()
    };
    let (s, v, _e, vcx) = setup(cx, AggregateKind::Unreads, src);
    v.update(vcx, |v, cx| v.request_mark_all_read(cx));
    assert!(v.read_with(vcx, |v, _| v.confirming()));
    assert_eq!(
        s.read_with(vcx, |s, _| s.marked),
        0,
        "nothing before confirm"
    );
    v.update(vcx, |v, cx| v.cancel_mark_all_read(cx));
    assert!(!v.read_with(vcx, |v, _| v.confirming()));
    assert_eq!(s.read_with(vcx, |s, _| s.marked), 0);
    v.update(vcx, |v, cx| {
        v.request_mark_all_read(cx);
        v.confirm_mark_all_read(cx);
    });
    assert_eq!(s.read_with(vcx, |s, _| s.marked), 1);
    assert!(!v.read_with(vcx, |v, _| v.confirming()));
}

#[gpui::test]
fn long_lists_draw_a_page_then_show_more(cx: &mut TestAppContext) {
    let src = Src {
        unreads: (0..250)
            .map(|i| unread("w1", "Alpha", &format!("C{i}"), 0, "8.000001"))
            .collect(),
        ..Default::default()
    };
    let (_s, v, _e, vcx) = setup(cx, AggregateKind::Unreads, src);
    vcx.run_until_parked();
    assert_eq!(v.read_with(vcx, |v, _| v.shown()), components::PAGE);
    assert!(vcx.debug_bounds("aggregate-row-0").is_some());
    assert!(
        vcx.debug_bounds("aggregate-row-150").is_none(),
        "rows past the page are not laid out"
    );
    assert!(vcx.debug_bounds("aggregate-show-more").is_some());
    v.update(vcx, |v, cx| v.show_more(cx));
    vcx.run_until_parked();
    assert_eq!(v.read_with(vcx, |v, _| v.shown()), 2 * components::PAGE);
    assert!(vcx.debug_bounds("aggregate-row-150").is_some());
}

#[gpui::test]
fn only_a_change_of_rows_redraws(cx: &mut TestAppContext) {
    let src = Src {
        unreads: vec![unread("w1", "Alpha", "C1", 0, "8.000001")],
        ..Default::default()
    };
    let (s, v, _e, vcx) = setup(cx, AggregateKind::Unreads, src);
    let redraws = Rc::new(std::cell::Cell::new(0u32));
    let n = redraws.clone();
    vcx.update(|_, cx| {
        cx.observe(&v, move |_, _| n.set(n.get() + 1)).detach();
    });
    // The manager notifies on every session change; the rows did not change.
    s.update(vcx, |_, cx| cx.notify());
    vcx.run_until_parked();
    assert_eq!(redraws.get(), 0, "same rows: no redraw");
    s.update(vcx, |s, cx| {
        s.unreads.push(unread("w2", "Beta", "C2", 1, "9.000001"));
        cx.notify();
    });
    vcx.run_until_parked();
    assert_eq!(redraws.get(), 1, "new row: one redraw");
    assert_eq!(entries(&v, vcx).len(), 2);
}

#[gpui::test]
fn unread_rows_show_previews_and_mark_one_read(cx: &mut TestAppContext) {
    let mut src = Src {
        unreads: vec![
            unread("w1", "Alpha", "C1", 0, "8.000001"),
            unread("w2", "Beta", "C2", 0, "6.000001"),
        ],
        ..Default::default()
    };
    src.previews.insert(
        cid("C1"),
        vec![PreviewLine {
            id: domain::test_support::mid("C1", "7.000001"),
            author: "Ana Reyes".into(),
            avatar: None,
            time: "10:02".into(),
            text: "Idle CPU is back under budget".into(),
            mention: false,
        }],
    );
    let (s, v, events, vcx) = setup(cx, AggregateKind::Unreads, src);
    vcx.run_until_parked();
    let rows = v.read_with(vcx, |v, _| v.rows().to_vec());
    assert_eq!(rows[0].previews.len(), 1);
    assert_eq!(&*rows[0].previews[0].text, "Idle CPU is back under budget");
    assert!(rows[1].previews.is_empty());
    assert!(vcx.debug_bounds("aggregate-preview-0-0").is_some());
    let button = vcx
        .debug_bounds("aggregate-mark-read-1")
        .expect("each unread row has Mark read");
    vcx.simulate_click(button.center(), gpui::Modifiers::none());
    assert_eq!(
        s.read_with(vcx, |s, _| s.marked_one.clone()),
        [(WorkspaceKey::new("fake", "w2"), cid("C2"), ts("6.000001"))],
        "the painted row's conversation at its painted newest message"
    );
    assert!(
        events.borrow().is_empty(),
        "Mark read does not open the row"
    );
}

#[gpui::test]
fn previews_are_read_for_shown_rows_once_per_change(cx: &mut TestAppContext) {
    let src = Src {
        unreads: (0..250)
            .map(|i| unread("w1", "Alpha", &format!("C{i}"), 0, "8.000001"))
            .collect(),
        ..Default::default()
    };
    let (s, v, _e, vcx) = setup(cx, AggregateKind::Unreads, src);
    vcx.run_until_parked();
    let reads = |vcx: &mut VisualTestContext| s.read_with(vcx, |s, _| s.preview_reads.get());
    assert_eq!(reads(vcx), components::PAGE as u32, "only the shown page");
    s.update(vcx, |_, cx| cx.notify());
    vcx.run_until_parked();
    assert_eq!(
        reads(vcx),
        components::PAGE as u32,
        "unchanged rows are not read again"
    );
    s.update(vcx, |s, cx| {
        s.unreads[0].latest = Some(ts("9.000001"));
        cx.notify();
    });
    vcx.run_until_parked();
    assert_eq!(
        reads(vcx),
        components::PAGE as u32 + 1,
        "a changed row is read again"
    );
    v.update(vcx, |v, cx| v.show_more(cx));
    vcx.run_until_parked();
    assert_eq!(reads(vcx), 2 * components::PAGE as u32 + 1);
}

fn preview(c: &str, t: &str, who: &str, text: &str) -> PreviewLine {
    PreviewLine {
        id: domain::test_support::mid(c, t),
        author: who.to_string().into(),
        avatar: None,
        time: "10:00".into(),
        text: text.to_string().into(),
        mention: false,
    }
}

#[test]
fn mention_spans_mark_at_names() {
    let t = "@Marta can you own it, @Jo? mail a@b.c";
    let got: Vec<&str> = components::mention_spans(t)
        .into_iter()
        .map(|r| &t[r])
        .collect();
    assert_eq!(got, ["@Marta", "@Jo"], "a mid-word @ is no mention");
    assert!(components::mention_spans("@ alone").is_empty());
    assert!(components::mention_spans("").is_empty());
}

#[gpui::test]
fn activity_tabs_switch_views(cx: &mut TestAppContext) {
    let src = Src {
        unreads: vec![
            unread("w1", "Alpha", "C1", 2, "8.000001"),
            unread("w2", "Beta", "C2", 0, "7.000001"),
        ],
        ..Default::default()
    };
    let (_s, v, events, vcx) = setup(cx, AggregateKind::Unreads, src);
    vcx.run_until_parked();
    assert_eq!(v.read_with(vcx, |v, _| v.tab_counts()), (2, 1));
    for tab in [0usize, 1, 2, 3] {
        let sel: &'static str = Box::leak(format!("aggregate-tab-{tab}").into_boxed_str());
        assert!(vcx.debug_bounds(sel).is_some(), "{sel} is drawn");
    }
    // Unreads is open: choosing it again does nothing.
    v.update(vcx, |v, cx| {
        v.select_tab(components::ActivityTab::Unreads, cx)
    });
    assert!(events.borrow().is_empty());
    let mentions = vcx.debug_bounds("aggregate-tab-2").expect("Mentions tab");
    vcx.simulate_click(mentions.center(), gpui::Modifiers::none());
    v.update(vcx, |v, cx| {
        v.select_tab(components::ActivityTab::Threads, cx)
    });
    v.update(vcx, |v, cx| {
        v.select_tab(components::ActivityTab::Later, cx)
    });
    assert_eq!(
        *events.borrow(),
        [
            AggregateEvent::Switch(AggregateKind::Mentions),
            AggregateEvent::OpenCollection { threads: true },
            AggregateEvent::OpenCollection { threads: false },
        ]
    );
}

#[gpui::test]
fn scheduled_has_no_activity_tabs(cx: &mut TestAppContext) {
    let (_s, _v, _e, vcx) = setup(cx, AggregateKind::Scheduled, Src::default());
    vcx.run_until_parked();
    assert!(vcx.debug_bounds("aggregate-tab-0").is_none());
    assert!(vcx.debug_bounds("aggregate-chip-workspaces").is_none());
}

#[gpui::test]
fn a_group_folds_to_its_authors(cx: &mut TestAppContext) {
    let mut src = Src {
        unreads: vec![unread("w1", "Alpha", "C1", 0, "8.000001")],
        ..Default::default()
    };
    src.previews.insert(
        cid("C1"),
        vec![
            preview("C1", "5.000001", "Lena", "one"),
            preview("C1", "6.000001", "Tomás", "two"),
            preview("C1", "7.000001", "Lena", "three"),
            preview("C1", "7.500001", "Ana", "four"),
        ],
    );
    let (_s, v, events, vcx) = setup(cx, AggregateKind::Unreads, src);
    vcx.run_until_parked();
    assert!(vcx.debug_bounds("aggregate-preview-0-0").is_some());
    let fold = vcx.debug_bounds("aggregate-fold-0").expect("chevron");
    vcx.simulate_click(fold.center(), gpui::Modifiers::none());
    vcx.run_until_parked();
    assert!(v.read_with(vcx, |v, _| v.is_collapsed(0)));
    assert!(
        vcx.debug_bounds("aggregate-preview-0-0").is_none(),
        "folded"
    );
    assert!(vcx.debug_bounds("aggregate-collapsed-0").is_some());
    assert!(
        events.borrow().is_empty(),
        "the chevron does not open the row"
    );
    v.update(vcx, |v, cx| v.toggle_fold(0, cx));
    vcx.run_until_parked();
    assert!(
        vcx.debug_bounds("aggregate-preview-0-0").is_some(),
        "unfolded"
    );
    assert!(vcx.debug_bounds("aggregate-collapsed-0").is_none());
}

#[gpui::test]
fn a_group_shows_more_of_its_previews(cx: &mut TestAppContext) {
    let mut src = Src {
        unreads: vec![unread("w1", "Alpha", "C1", 0, "8.000001")],
        ..Default::default()
    };
    src.previews.insert(
        cid("C1"),
        (0..5)
            .map(|n| preview("C1", &format!("{n}.000001"), "Ana", "hi"))
            .collect(),
    );
    let (_s, _v, events, vcx) = setup(cx, AggregateKind::Unreads, src);
    vcx.run_until_parked();
    let last = components::PREVIEW_FOLD - 1;
    let sel = |n: usize| -> &'static str {
        Box::leak(format!("aggregate-preview-0-{n}").into_boxed_str())
    };
    assert!(vcx.debug_bounds(sel(last)).is_some());
    assert!(vcx.debug_bounds(sel(last + 1)).is_none(), "the rest wait");
    let more = vcx
        .debug_bounds("aggregate-group-more-0")
        .expect("Show 2 more messages");
    vcx.simulate_click(more.center(), gpui::Modifiers::none());
    vcx.run_until_parked();
    assert!(vcx.debug_bounds(sel(4)).is_some(), "every held preview");
    assert!(vcx.debug_bounds("aggregate-group-more-0").is_none());
    assert!(events.borrow().is_empty(), "the link does not open the row");
}

#[gpui::test]
fn filters_narrow_the_rows(cx: &mut TestAppContext) {
    let src = Src {
        unreads: vec![
            unread("w1", "Alpha", "C1", 2, "8.000001"),
            unread("w2", "Beta", "C2", 0, "7.000001"),
            unread("w2", "Beta", "C3", 1, "6.000001"),
        ],
        ..Default::default()
    };
    let (s, v, _e, vcx) = setup(cx, AggregateKind::Unreads, src);
    vcx.run_until_parked();
    let titles = |v: &Entity<AggregateView<Src>>, vcx: &mut VisualTestContext| -> Vec<String> {
        v.read_with(vcx, |v, _| {
            v.rows().iter().map(|e| e.title.clone()).collect()
        })
    };
    let chip = vcx
        .debug_bounds("aggregate-chip-mentions")
        .expect("Mentions only");
    vcx.simulate_click(chip.center(), gpui::Modifiers::none());
    vcx.run_until_parked();
    assert!(v.read_with(vcx, |v, _| v.mentions_only()));
    assert_eq!(titles(&v, vcx), ["#C1", "#C3"]);
    v.update(vcx, |v, cx| {
        v.set_workspace_filter(Some(WorkspaceKey::new("fake", "w2")), cx)
    });
    assert_eq!(titles(&v, vcx), ["#C3"]);
    // Counts stay the unfiltered ones.
    assert_eq!(v.read_with(vcx, |v, _| v.tab_counts()), (3, 2));
    // Mark all read marks only the rows shown.
    v.update(vcx, |v, cx| {
        v.request_mark_all_read(cx);
        v.confirm_mark_all_read(cx);
    });
    assert_eq!(s.read_with(vcx, |s, _| s.marked), 0);
    assert_eq!(
        s.read_with(vcx, |s, _| s.marked_one.clone()),
        [(WorkspaceKey::new("fake", "w2"), cid("C3"), ts("6.000001"))]
    );
    v.update(vcx, |v, cx| {
        v.set_mentions_only(false, cx);
        v.set_workspace_filter(None, cx);
    });
    assert_eq!(titles(&v, vcx), ["#C1", "#C2", "#C3"]);
}

#[gpui::test]
fn the_workspace_menu_picks_a_workspace(cx: &mut TestAppContext) {
    let src = Src {
        unreads: vec![
            unread("w1", "Alpha", "C1", 0, "8.000001"),
            unread("w2", "Beta", "C2", 0, "7.000001"),
        ],
        ..Default::default()
    };
    let (_s, v, _e, vcx) = setup(cx, AggregateKind::Unreads, src);
    vcx.run_until_parked();
    let chip = vcx
        .debug_bounds("aggregate-chip-workspaces")
        .expect("All workspaces");
    vcx.simulate_click(chip.center(), gpui::Modifiers::none());
    vcx.run_until_parked();
    assert!(vcx.debug_bounds("aggregate-ws-menu").is_some());
    // "All workspaces", Alpha, Beta.
    let beta = vcx.debug_bounds("aggregate-ws-item-2").expect("Beta");
    vcx.simulate_click(beta.center(), gpui::Modifiers::none());
    vcx.run_until_parked();
    assert_eq!(
        v.read_with(vcx, |v, _| v.workspace_filter().cloned()),
        Some(WorkspaceKey::new("fake", "w2"))
    );
    assert!(vcx.debug_bounds("aggregate-ws-menu").is_none(), "closed");
    assert_eq!(v.read_with(vcx, |v, _| v.rows().len()), 1);
}

#[gpui::test]
fn open_channel_opens_the_group(cx: &mut TestAppContext) {
    let mut dm = unread("w1", "Alpha", "D1", 0, "7.000001");
    dm.kind = domain::ConversationKind::Direct;
    dm.label = "Ana Reyes".into();
    let src = Src {
        unreads: vec![unread("w1", "Alpha", "C1", 0, "8.000001"), dm],
        ..Default::default()
    };
    let (_s, _v, events, vcx) = setup(cx, AggregateKind::Unreads, src);
    vcx.run_until_parked();
    assert!(
        vcx.debug_bounds("aggregate-open-channel-1").is_none(),
        "a direct message has no Open channel"
    );
    let open = vcx
        .debug_bounds("aggregate-open-channel-0")
        .expect("Open channel");
    vcx.simulate_click(open.center(), gpui::Modifiers::none());
    assert_eq!(
        *events.borrow(),
        [AggregateEvent::Open {
            workspace: WorkspaceKey::new("fake", "w1"),
            target: AggregateTarget::Conversation(cid("C1")),
        }]
    );
}

#[gpui::test]
fn muted_and_kind_reach_the_rows(cx: &mut TestAppContext) {
    let mut muted = unread("w1", "Alpha", "C1", 2, "8.000001");
    muted.muted = true;
    let src = Src {
        unreads: vec![muted],
        ..Default::default()
    };
    let (_s, v, _e, vcx) = setup(cx, AggregateKind::Unreads, src);
    vcx.run_until_parked();
    let rows = v.read_with(vcx, |v, _| v.rows().to_vec());
    assert!(rows[0].muted, "a muted row draws its badge grey");
    assert_eq!(rows[0].kind, Some(domain::ConversationKind::Channel));
    assert!(vcx.debug_bounds("aggregate-badge-0").is_some());
}

fn later(
    ws: &str,
    name: &str,
    c: &str,
    t: &str,
    saved_at: i64,
    due: Option<i64>,
    done: bool,
) -> LaterItem {
    let message = MessageId {
        conversation: cid(c),
        ts: ts(t),
    };
    LaterItem {
        workspace: tag(ws, name),
        preview: Preview {
            message,
            author: "Ana".into(),
            text: format!("saved {t}"),
            time: String::new(),
            loading: false,
        },
        conversation: format!("#{c}").into(),
        saved_at,
        due,
        done,
    }
}

/// Message timestamps of the shown Later groups, by workspace name.
fn later_shown(
    v: &Entity<AggregateView<Src>>,
    cx: &mut VisualTestContext,
) -> Vec<(String, Vec<String>)> {
    v.read_with(cx, |v, _| {
        v.later_shown()
            .into_iter()
            .map(|g| {
                (
                    g.workspace.name.to_string(),
                    g.rows
                        .iter()
                        .map(|r| r.item.preview.message.ts.0.to_string())
                        .collect(),
                )
            })
            .collect()
    })
}

fn later_src() -> Src {
    Src {
        unreads: vec![unread("w1", "Alpha", "C1", 0, "8.000001")],
        later: vec![
            // Alpha: two without a due date, one due later, one overdue, one done.
            later("w1", "Alpha", "C1", "1.000001", 100, None, false),
            later("w2", "Beta", "C2", "2.000001", 300, None, false),
            later("w1", "Alpha", "C1", "3.000001", 500, None, false),
            later(
                "w1",
                "Alpha",
                "C1",
                "4.000001",
                50,
                Some(NOW + 3_600),
                false,
            ),
            later(
                "w1",
                "Alpha",
                "C1",
                "5.000001",
                40,
                Some(NOW - 3_600),
                false,
            ),
            later("w2", "Beta", "C2", "6.000001", 900, None, true),
        ],
        ..Default::default()
    }
}

#[gpui::test]
fn later_aside_groups_every_workspace_due_first_then_newest(cx: &mut TestAppContext) {
    let (src, v, _e, vcx) = setup(cx, AggregateKind::Unreads, later_src());
    assert_eq!(
        src.read_with(vcx, |s, _| s.later_loads),
        1,
        "All unreads asks every workspace for its Later list"
    );
    assert_eq!(
        later_shown(&v, vcx),
        [
            (
                "Alpha".to_string(),
                vec!["5.000001", "4.000001", "3.000001", "1.000001"]
                    .into_iter()
                    .map(String::from)
                    .collect::<Vec<_>>()
            ),
            ("Beta".to_string(), vec!["2.000001".to_string()]),
        ],
        "grouped by workspace in source order; due soonest first, then newest saved; done hidden"
    );
    let overdue = v.read_with(vcx, |v, _| {
        let g = v.later_shown();
        (
            g[0].rows[0].overdue,
            g[0].rows[0].due.clone(),
            g[0].rows[1].overdue,
        )
    });
    assert!(overdue.0, "past due and not done: overdue");
    assert!(overdue.1.is_some_and(|d| d.starts_with("Overdue")));
    assert!(!overdue.2);
    // The Done chip shows only the done items.
    vcx.run_until_parked();
    let done = vcx.debug_bounds("later-chip-done").expect("Done chip");
    vcx.simulate_click(done.center(), gpui::Modifiers::none());
    vcx.run_until_parked();
    assert!(v.read_with(vcx, |v, _| v.later_done()));
    assert_eq!(
        later_shown(&v, vcx),
        [("Beta".to_string(), vec!["6.000001".to_string()])]
    );
}

#[gpui::test]
fn later_aside_row_opens_its_message_in_its_workspace(cx: &mut TestAppContext) {
    let (_s, _v, events, vcx) = setup(cx, AggregateKind::Unreads, later_src());
    vcx.simulate_resize(gpui::size(gpui::px(1440.0), gpui::px(900.0)));
    vcx.run_until_parked();
    assert!(
        vcx.debug_bounds("later-aside").is_some(),
        "a wide window shows the aside"
    );
    // Group 1 (Beta), row 0.
    let row = vcx.debug_bounds("later-row-1-0").expect("Beta's row");
    vcx.simulate_click(row.center(), gpui::Modifiers::none());
    assert_eq!(
        *events.borrow(),
        [AggregateEvent::Open {
            workspace: WorkspaceKey::new("fake", "w2"),
            target: AggregateTarget::Message(MessageId {
                conversation: cid("C2"),
                ts: ts("2.000001"),
            }),
        }]
    );
}

#[gpui::test]
fn later_aside_hides_in_a_narrow_window(cx: &mut TestAppContext) {
    let (_s, _v, _e, vcx) = setup(cx, AggregateKind::Unreads, later_src());
    vcx.simulate_resize(gpui::size(gpui::px(1000.0), gpui::px(800.0)));
    vcx.run_until_parked();
    assert!(
        vcx.debug_bounds("later-aside").is_none(),
        "too narrow: no aside"
    );
    assert!(
        vcx.debug_bounds("aggregate-row-0").is_some(),
        "the unreads still show"
    );
    vcx.simulate_resize(gpui::size(gpui::px(1440.0), gpui::px(900.0)));
    vcx.run_until_parked();
    assert!(vcx.debug_bounds("later-aside").is_some());
}

#[gpui::test]
fn later_aside_follows_the_live_sidebar_width(cx: &mut TestAppContext) {
    let (_s, v, _e, vcx) = setup(cx, AggregateKind::Unreads, later_src());
    vcx.simulate_resize(gpui::size(gpui::px(1100.0), gpui::px(800.0)));
    vcx.run_until_parked();
    assert!(
        vcx.debug_bounds("later-aside").is_some(),
        "the default sidebar leaves room"
    );
    v.update(vcx, |v, cx| v.set_sidebar_width(gpui::px(480.0), cx));
    vcx.run_until_parked();
    assert!(
        vcx.debug_bounds("later-aside").is_none(),
        "a 480 px sidebar takes the room"
    );
    v.update(vcx, |v, cx| v.set_sidebar_width(gpui::px(0.0), cx));
    vcx.run_until_parked();
    assert!(
        vcx.debug_bounds("later-aside").is_some(),
        "a closed sidebar leaves it"
    );
}

#[gpui::test]
fn later_aside_only_beside_unreads(cx: &mut TestAppContext) {
    let (src, _v, _e, vcx) = setup(cx, AggregateKind::Mentions, later_src());
    vcx.run_until_parked();
    assert!(vcx.debug_bounds("later-aside").is_none());
    assert_eq!(src.read_with(vcx, |s, _| s.later_loads), 0);
}

/// A second click on the workspace chip closes its open menu (the press
/// outside the menu must not let the chip's click reopen it).
#[gpui::test]
fn clicking_the_workspace_chip_again_closes_its_menu(cx: &mut TestAppContext) {
    let src = Src {
        unreads: vec![
            unread("w1", "Alpha", "C1", 0, "8.000001"),
            unread("w2", "Beta", "C2", 0, "7.000001"),
        ],
        ..Default::default()
    };
    let (_s, _v, _e, vcx) = setup(cx, AggregateKind::Unreads, src);
    let click = |vcx: &mut VisualTestContext| {
        vcx.run_until_parked();
        vcx.update(|w, cx| w.draw(cx).clear(cx));
        let chip = vcx
            .debug_bounds("aggregate-chip-workspaces")
            .expect("All workspaces");
        vcx.simulate_click(chip.center(), gpui::Modifiers::none());
        vcx.run_until_parked();
        vcx.update(|w, cx| w.draw(cx).clear(cx));
    };
    click(vcx);
    assert!(vcx.debug_bounds("aggregate-ws-menu").is_some());
    click(vcx);
    assert!(vcx.debug_bounds("aggregate-ws-menu").is_none(), "closed");
    click(vcx);
    assert!(vcx.debug_bounds("aggregate-ws-menu").is_some(), "reopens");
}

fn feed_row(ws: &str, key: &str, kind: domain::ActivityKind, at: i64, unread: bool) -> ActivityRow {
    ActivityRow {
        workspace: tag(ws, ws),
        key: Arc::from(key),
        kind,
        unread,
        at,
        conversation: "#general".into(),
        actor: Some("Lena".into()),
        reaction: None,
        text: None,
        count: 0,
        target: AggregateTarget::Message(MessageId {
            conversation: cid("C1"),
            ts: ts(&format!("{at}.000001")),
        }),
    }
}

fn feed_src() -> Src {
    let mut reaction = feed_row("w1", "a", domain::ActivityKind::Reaction, NOW - 60, true);
    reaction.reaction = Some("tada".into());
    let mut thread = feed_row("w2", "b", domain::ActivityKind::Thread, NOW - 30, true);
    thread.count = 3;
    let mention = feed_row("w1", "c", domain::ActivityKind::Mention, NOW - 90, false);
    Src {
        has_activity: true,
        activity: vec![reaction, thread, mention],
        ..Default::default()
    }
}

#[gpui::test]
fn the_all_tab_needs_an_activity_feed(cx: &mut TestAppContext) {
    let (_s, _v, _e, vcx) = setup(cx, AggregateKind::Unreads, Src::default());
    vcx.run_until_parked();
    assert!(vcx.debug_bounds("aggregate-tab-4").is_none());
    assert!(vcx.debug_bounds("aggregate-tab-0").is_some());
}

#[gpui::test]
fn the_all_tab_comes_first_and_switches_to_activity(cx: &mut TestAppContext) {
    let (_s, v, events, vcx) = setup(cx, AggregateKind::Unreads, feed_src());
    vcx.run_until_parked();
    let all = vcx.debug_bounds("aggregate-tab-4").expect("All tab");
    let unreads = vcx.debug_bounds("aggregate-tab-0").expect("Unreads tab");
    assert!(all.origin.x < unreads.origin.x, "All is the first tab");
    vcx.simulate_click(all.center(), gpui::Modifiers::none());
    assert_eq!(
        *events.borrow(),
        [AggregateEvent::Switch(AggregateKind::Activity)]
    );
    // The count is the unread rows (two of three).
    assert_eq!(v.read_with(vcx, |v, _| v.activity_count()), Some(2));
}

#[gpui::test]
fn the_activity_view_loads_the_feed_and_lists_newest_first(cx: &mut TestAppContext) {
    let (s, v, _e, vcx) = setup(cx, AggregateKind::Activity, feed_src());
    vcx.run_until_parked();
    assert_eq!(s.read_with(vcx, |s, _| s.activity_loads), 1);
    let rows = entries(&v, vcx);
    let keys: Vec<&str> = rows
        .iter()
        .map(|e| &*e.activity.as_ref().expect("card").key)
        .collect();
    assert_eq!(keys, ["b", "a", "c"], "newest first across workspaces");
    let summary = |i: usize| rows[i].activity.as_ref().unwrap().summary.to_string();
    assert_eq!(summary(0), "3 new replies");
    assert!(summary(1).starts_with("Reacted"), "{}", summary(1));
    assert_eq!(summary(2), "Mentioned you");
    assert!(vcx.debug_bounds("aggregate-row-0").is_some());
    assert!(vcx.debug_bounds("aggregate-activity-dot-0").is_some());
    assert!(
        vcx.debug_bounds("aggregate-activity-dot-2").is_none(),
        "read"
    );
}

#[gpui::test]
fn opening_an_unread_activity_row_marks_it_read_once(cx: &mut TestAppContext) {
    let (s, v, events, vcx) = setup(cx, AggregateKind::Activity, feed_src());
    vcx.run_until_parked();
    v.update(vcx, |v, cx| v.open(1, cx));
    assert_eq!(
        s.read_with(vcx, |s, _| s.activity_marked.clone()),
        [(WorkspaceKey::new("fake", "w1"), Arc::from("a"))]
    );
    assert!(matches!(
        events.borrow().as_slice(),
        [AggregateEvent::Open {
            target: AggregateTarget::Message(_),
            ..
        }]
    ));
}

#[gpui::test]
fn opening_a_read_activity_row_does_not_mark(cx: &mut TestAppContext) {
    let (s, v, events, vcx) = setup(cx, AggregateKind::Activity, feed_src());
    vcx.run_until_parked();
    v.update(vcx, |v, cx| v.open(2, cx));
    assert!(s.read_with(vcx, |s, _| s.activity_marked.is_empty()));
    assert_eq!(events.borrow().len(), 1);
}

#[gpui::test]
fn the_activity_view_has_its_own_empty_text(cx: &mut TestAppContext) {
    let src = Src {
        has_activity: true,
        ..Default::default()
    };
    let (_s, _v, _e, vcx) = setup(cx, AggregateKind::Activity, src);
    vcx.run_until_parked();
    assert!(vcx.debug_bounds("aggregate-row-0").is_none());
}

/// A row's preview lines are often by one person: with accessibility on, each
/// line's avatar still gets its own node id (PAR-147: two avatars with one id
/// panic a debug build and drop the node in a release build).
#[gpui::test]
fn preview_lines_by_one_author_have_unique_accessibility_ids(cx: &mut TestAppContext) {
    let mut src = Src {
        unreads: vec![unread("w1", "Alpha", "C1", 0, "8.000001")],
        ..Default::default()
    };
    let line = |ts: &str| PreviewLine {
        id: domain::test_support::mid("C1", ts),
        author: "Ana Reyes".into(),
        avatar: None,
        time: "10:02".into(),
        text: "Idle CPU is back under budget".into(),
        mention: false,
    };
    src.previews
        .insert(cid("C1"), vec![line("6.000001"), line("7.000001")]);
    let (_s, v, _events, vcx) = setup(cx, AggregateKind::Unreads, src);
    vcx.simulate_accessibility_activation();
    vcx.run_until_parked();
    assert_eq!(v.read_with(vcx, |v, _| v.rows()[0].previews.len()), 2);
    let avatars = crate::common::a11y_nodes(vcx)
        .into_iter()
        .filter(|(role, label)| role == "Image" && label == "Ana Reyes")
        .count();
    assert_eq!(avatars, 2, "one avatar node per preview line");
}

#[gpui::test]
fn the_workspace_menu_items_are_named(cx: &mut TestAppContext) {
    let src = Src {
        unreads: vec![
            unread("w1", "Alpha", "C1", 0, "8.000001"),
            unread("w2", "Beta", "C2", 0, "7.000001"),
        ],
        ..Default::default()
    };
    let (_s, _v, _e, vcx) = setup(cx, AggregateKind::Unreads, src);
    vcx.run_until_parked();
    let chip = vcx
        .debug_bounds("aggregate-chip-workspaces")
        .expect("All workspaces");
    vcx.simulate_click(chip.center(), gpui::Modifiers::none());
    vcx.run_until_parked();
    assert_eq!(
        common::menu_item_names(vcx),
        ["All workspaces", "Alpha", "Beta"]
    );
}

fn aggregate_hello(cx: &mut TestAppContext, mode: Mode) {
    mode.apply(cx);
    let (_s, _v, _e, vcx) = setup(cx, AggregateKind::Unreads, Src::default());
    assert_hello(vcx, "aggregate-empty", mode);
}

fn later_hello(cx: &mut TestAppContext, mode: Mode) {
    mode.apply(cx);
    let (_s, _v, _e, vcx) = setup(cx, AggregateKind::Unreads, Src::default());
    vcx.simulate_resize(gpui::size(gpui::px(1440.0), gpui::px(900.0)));
    assert_hello(vcx, "later-empty", mode);
}

#[gpui::test]
fn an_empty_aggregate_says_hello(cx: &mut TestAppContext) {
    aggregate_hello(cx, Mode::Live);
}

#[gpui::test]
fn an_empty_aggregate_says_hello_reduced(cx: &mut TestAppContext) {
    aggregate_hello(cx, Mode::Reduced);
}

#[gpui::test]
fn an_empty_aggregate_says_hello_frozen(cx: &mut TestAppContext) {
    aggregate_hello(cx, Mode::Frozen);
}

#[gpui::test]
fn the_empty_later_aside_says_hello(cx: &mut TestAppContext) {
    later_hello(cx, Mode::Live);
}

#[gpui::test]
fn the_empty_later_aside_says_hello_reduced(cx: &mut TestAppContext) {
    later_hello(cx, Mode::Reduced);
}

#[gpui::test]
fn the_empty_later_aside_says_hello_frozen(cx: &mut TestAppContext) {
    later_hello(cx, Mode::Frozen);
}

/// The view's width in a window at its minimum width, beside the rail and
/// the sidebar.
fn narrow_view() -> gpui::Size<gpui::Pixels> {
    let m = themes::metrics::LAYOUT_WINDOW_MIN_WIDTH;
    gpui::size(
        m - themes::metrics::layout_rail() - themes::metrics::layout_sidebar(),
        gpui::px(700.0),
    )
}

const LONG_WORKSPACE: &str = "Example Workspace for International Launch Operations";

fn long_workspace_src() -> Src {
    Src {
        unreads: vec![
            unread(LONG_WORKSPACE, LONG_WORKSPACE, "general", 3, "1.000000"),
            unread(LONG_WORKSPACE, LONG_WORKSPACE, "launch", 0, "2.000000"),
        ],
        ..Src::default()
    }
}

fn resize(vcx: &mut VisualTestContext, size: gpui::Size<gpui::Pixels>) {
    vcx.simulate_resize(size);
    vcx.run_until_parked();
}

fn width(vcx: &mut VisualTestContext, selector: &'static str) -> gpui::Pixels {
    vcx.debug_bounds(selector)
        .unwrap_or_else(|| panic!("{selector} is drawn"))
        .size
        .width
}

fn in_locale(vcx: &mut VisualTestContext, code: &str) {
    let pref = i18n::LocalePref::Code(code.parse().expect("language tag"));
    vcx.update(|_, cx| i18n::gpui::set_pref(cx, pref));
    vcx.run_until_parked();
}

#[gpui::test]
fn narrow_rows_cut_the_workspace_before_the_channel(cx: &mut TestAppContext) {
    let (_s, _v, _e, vcx) = setup(cx, AggregateKind::Unreads, long_workspace_src());
    for code in ["en", "es", "ca"] {
        in_locale(vcx, code);
        resize(vcx, gpui::size(gpui::px(1440.0), gpui::px(900.0)));
        let names = [
            width(vcx, "aggregate-name-0"),
            width(vcx, "aggregate-name-1"),
        ];
        let tag = width(vcx, "aggregate-tag-0");
        let badge = width(vcx, "aggregate-badge-0");
        resize(vcx, narrow_view());
        assert_eq!(width(vcx, "aggregate-name-0"), names[0], "{code}: general");
        assert_eq!(width(vcx, "aggregate-name-1"), names[1], "{code}: launch");
        assert!(
            width(vcx, "aggregate-tag-0") < tag,
            "{code}: the tag gives way"
        );
        assert_eq!(width(vcx, "aggregate-badge-0"), badge, "{code}: the count");
        let row = vcx.debug_bounds("aggregate-row-0").expect("row");
        let mark = vcx.debug_bounds("aggregate-mark-read-0").expect("mark");
        assert!(mark.right() <= row.right(), "{code}: {mark:?} in {row:?}");
    }
}

#[gpui::test]
fn a_cut_workspace_tag_keeps_its_full_name(cx: &mut TestAppContext) {
    let (_s, _v, _e, vcx) = setup(cx, AggregateKind::Unreads, long_workspace_src());
    resize(vcx, narrow_view());
    let nodes = common::a11y_nodes(vcx);
    assert!(
        common::has_node(&nodes, "Label", LONG_WORKSPACE),
        "{nodes:?}"
    );
}

#[gpui::test]
fn a_tighter_row_drops_the_words_of_open_channel(cx: &mut TestAppContext) {
    let (_s, _v, events, vcx) = setup(cx, AggregateKind::Unreads, long_workspace_src());
    resize(vcx, gpui::size(gpui::px(1440.0), gpui::px(900.0)));
    let name = width(vcx, "aggregate-name-0");
    let words = width(vcx, "aggregate-open-channel-0");
    resize(vcx, gpui::size(gpui::px(390.0), gpui::px(700.0)));
    let open = vcx
        .debug_bounds("aggregate-open-channel-0")
        .expect("open channel");
    assert!(
        open.size.width < words,
        "{open:?} is narrower than {words:?}"
    );
    assert_eq!(open.size.width, themes::metrics::LAYOUT_ICON_BUTTON_SM);
    assert_eq!(width(vcx, "aggregate-name-0"), name, "the name is whole");
    let buttons = common::a11y_buttons(vcx);
    assert!(
        buttons
            .iter()
            .any(|(l, press)| l == "Open channel" && *press),
        "{buttons:?}"
    );
    vcx.simulate_click(open.center(), gpui::Modifiers::none());
    assert_eq!(events.borrow().len(), 1, "{:?}", events.borrow());
}

#[gpui::test]
fn the_wrapped_header_keeps_its_padding(cx: &mut TestAppContext) {
    let (_s, _v, _e, vcx) = setup(cx, AggregateKind::Unreads, long_workspace_src());
    for code in ["en", "es", "ca"] {
        in_locale(vcx, code);
        resize(vcx, narrow_view());
        let header = vcx.debug_bounds("aggregate-header").expect("header");
        let title = vcx.debug_bounds("aggregate-title").expect("title");
        let pad = title.top() - header.top();
        assert!(pad >= themes::metrics::SPACE_5, "{code}: {pad:?} above");
    }
}

/// A count badge in a header at the minimum window width stays whole, and
/// nothing overlaps or leaves the row.
#[gpui::test]
fn a_count_badge_fits_the_narrow_header(cx: &mut TestAppContext) {
    let src = Src {
        counts: [(
            cid("launch"),
            domain::HeldUnread {
                count: 99,
                partial: true,
            },
        )]
        .into(),
        ..long_workspace_src()
    };
    let (_s, _v, _e, vcx) = setup(cx, AggregateKind::Unreads, src);
    for code in ["en", "es", "ca"] {
        in_locale(vcx, code);
        resize(vcx, gpui::size(gpui::px(1440.0), gpui::px(900.0)));
        let count = width(vcx, "aggregate-count-1");
        resize(vcx, narrow_view());
        assert_eq!(width(vcx, "aggregate-count-1"), count, "{code}: the count");
        let row = vcx.debug_bounds("aggregate-row-1").expect("row");
        let parts = [
            "aggregate-name-1",
            "aggregate-tag-1",
            "aggregate-count-1",
            "aggregate-open-channel-1",
            "aggregate-mark-read-1",
        ]
        .map(|s| {
            vcx.debug_bounds(s)
                .unwrap_or_else(|| panic!("{s} is drawn"))
        });
        for pair in parts.windows(2) {
            assert!(pair[0].right() <= pair[1].left(), "{code}: {pair:?}");
        }
        assert!(
            parts[4].right() <= row.right(),
            "{code}: {parts:?} in {row:?}"
        );
    }
}

/// A group without mentions shows its unread count, muted (D2-19).
#[gpui::test]
fn every_unread_group_shows_a_count(cx: &mut TestAppContext) {
    let src = Src {
        unreads: vec![
            unread("w1", "Alpha", "C1", 0, "8.000001"),
            unread("w1", "Alpha", "C2", 3, "7.000001"),
        ],
        counts: [(
            cid("C1"),
            domain::HeldUnread {
                count: 4,
                partial: true,
            },
        )]
        .into(),
        ..Default::default()
    };
    let (_s, _v, _e, vcx) = setup(cx, AggregateKind::Unreads, src);
    vcx.run_until_parked();
    assert!(vcx.debug_bounds("aggregate-count-0").is_some());
    // Mentions keep their own badge.
    assert!(vcx.debug_bounds("aggregate-count-1").is_none());
    assert!(vcx.debug_bounds("aggregate-badge-1").is_some());
}

/// Catch-up and deletes change the held messages but neither the latest
/// message nor the read marker (D2-19).
#[gpui::test]
fn unread_count_follows_the_held_messages(cx: &mut TestAppContext) {
    let held = |count| domain::HeldUnread {
        count,
        partial: false,
    };
    let src = Src {
        unreads: vec![unread("w1", "Alpha", "C1", 0, "8.000001")],
        counts: [(cid("C1"), held(2))].into(),
        ..Default::default()
    };
    let (s, v, _e, vcx) = setup(cx, AggregateKind::Unreads, src);
    vcx.run_until_parked();
    for n in [10, 9] {
        s.update(vcx, |s, cx| {
            s.counts.insert(cid("C1"), held(n));
            cx.notify();
        });
        vcx.run_until_parked();
        assert_eq!(v.read_with(vcx, |v, _| v.rows()[0].count), Some(held(n)));
    }
}
