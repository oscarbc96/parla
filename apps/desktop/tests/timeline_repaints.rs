//! The open timeline is cached and reads the session untracked, so it draws
//! again only when something it shows changed or its size moved: a session
//! notification about presence or another conversation (typing or a post
//! there) draws nothing, while a renamed
//! member or channel, a custom emoji, the connection, a failed history page,
//! a file notice, a live call, a thread opening and a link preview do draw.

use std::sync::Arc;

use crate::support::*;
use components::Timeline;

use domain::test_support::{FakeProvider, Op, cid, conv, member, mid, uid};
use domain::{
    Block, Capabilities, ContentParser, CustomEmoji, EmojiRef, FileId, FileKind, FileRef, ImageRef,
    Inline, Message, ProviderError, ProviderEvent, ProviderExt, Reaction, RemoteUrl, RichText,
    Style,
};
use gpui::{Entity, TestAppContext, VisualTestContext};
use parla::root_view::{Phase, RootView};
use parla::session::WorkspaceSession;
use parla::workspaces::WorkspacesHandle;

/// `#C2` in a message is a channel mention.
struct Markup;

impl ContentParser for Markup {
    fn parse(&self, m: &Message) -> RichText {
        self.parse_text(&m.text)
    }

    fn parse_text(&self, text: &str) -> RichText {
        let mut inlines = Vec::new();
        for (i, part) in text.split("#C2").enumerate() {
            if i > 0 {
                inlines.push(Inline::Conversation {
                    id: cid("C2"),
                    label: None,
                });
            }
            inlines.push(Inline::Text {
                text: part.into(),
                style: Style::default(),
            });
        }
        RichText {
            blocks: Arc::from(vec![Block::Paragraph(inlines)]),
        }
    }
}

struct Rig {
    env: Env,
    session: Entity<WorkspaceSession>,
    timeline: Entity<Timeline<WorkspaceSession>>,
}

fn start(cx: &mut TestAppContext) -> (Rig, &mut VisualTestContext) {
    let p = Arc::new(
        FakeProvider::new("w1", uid("u1")).with_capabilities(Capabilities {
            custom_emoji: true,
            ..Default::default()
        }),
    );
    p.add_conversation(conv("C1", "general"));
    p.add_conversation(conv("C2", "random"));
    p.add_member(member("u1", "Me"));
    p.add_member(member("u2", "Other"));
    let mut m = Message::new(mid("C1", "2.000000"), Some(uid("u2")), Arc::from("see #C2"));
    m.reactions = Arc::from(vec![Reaction {
        emoji: EmojiRef {
            shortcode: Arc::from("party"),
            unicode: None,
            skin_tone: None,
        },
        count: 1,
        users: Arc::from(vec![uid("u2")]),
        me: false,
    }]);
    p.add_message(m);
    let e = env_with_parser(cx, "{}", vec![p], Some(Arc::new(Markup)));
    let dir = e.dir.path().to_path_buf();
    let w = workspaces(cx, &e);
    cx.update(|cx| {
        i18n::gpui::set_pref(cx, i18n::LocalePref::Code("en".parse().unwrap()));
        cx.set_global(parla::removal::AppDirs {
            data: dir.join("data"),
            cache: dir.join("cache"),
        });
        cx.set_global(WorkspacesHandle(w.clone()));
    });
    let (view, cxv) = cx.add_window_view(|window, cx| {
        let w = cx.global::<WorkspacesHandle>().0.clone();
        RootView::with_workspaces(&e.registry, w, window, cx)
    });
    settle(cxv);
    view.read_with(cxv, |v, _| assert_eq!(*v.phase(), Phase::Ready));
    let session = view.read_with(cxv, |v, _| v.session().unwrap().clone());
    e.providers[0].push_event(ProviderEvent::Connected { reconnect: false });
    session.update(cxv, |s, cx| s.open(cid("C1"), cx));
    settle_until(cxv, |cx| {
        session.read_with(cx, |s, _| {
            s.state()
                .windows
                .get(&cid("C1"))
                .is_some_and(|w| w.messages().len() == 1)
        })
    });
    // The connection lands on the provider's thread, so wait for it, then
    // for the timeline to stop drawing: a late setup draw must not count
    // against the first event a test pushes.
    settle_until(cxv, |cx| {
        session.read_with(cx, |s, _| !components::TimelineSource::offline(s))
    });
    let timeline = view.read_with(cxv, |v, _| v.timeline().unwrap().clone());
    let mut last = timeline.read_with(cxv, |t, _| t.renders());
    loop {
        settle(cxv);
        let now = timeline.read_with(cxv, |t, _| t.renders());
        if now == last {
            break;
        }
        last = now;
    }
    (
        Rig {
            env: e,
            session,
            timeline,
        },
        cxv,
    )
}

fn renders(r: &Rig, cx: &mut VisualTestContext) -> usize {
    r.timeline.read_with(cx, |t, _| t.renders())
}

/// Pushes `ev`, lets it land, and returns how many times the timeline drew.
fn drawn_by(r: &Rig, cx: &mut VisualTestContext, ev: ProviderEvent) -> usize {
    let before = renders(r, cx);
    r.env.providers[0].push_event(ev);
    settle(cx);
    renders(r, cx) - before
}

#[gpui::test]
async fn typing_presence_and_other_conversations_do_not_draw_the_open_timeline(
    cx: &mut TestAppContext,
) {
    let (r, cx) = start(cx);
    assert!(renders(&r, cx) > 0);
    // Typing in the open conversation grows the composer's "is typing" line
    // and so resizes the timeline, which is a real draw; typing elsewhere
    // still notifies the session and must draw nothing.
    let typing = ProviderEvent::Typing {
        conversation: cid("C2"),
        user: uid("u2"),
        thread: None,
    };
    let presence = ProviderEvent::Presence {
        user: uid("u2"),
        active: true,
    };
    let elsewhere = ProviderEvent::MessagePosted(Message::new(
        mid("C2", "3.000000"),
        Some(uid("u2")),
        Arc::from("hello"),
    ));
    for ev in [typing, presence, elsewhere] {
        assert_eq!(drawn_by(&r, cx, ev.clone()), 0, "{ev:?}");
    }
}

#[gpui::test]
async fn a_renamed_member_draws_the_timeline(cx: &mut TestAppContext) {
    let (r, cx) = start(cx);
    let ev = ProviderEvent::MemberUpdated(member("u2", "Renamed"));
    assert!(drawn_by(&r, cx, ev) > 0);
}

#[gpui::test]
async fn a_renamed_channel_in_a_mention_draws_the_timeline(cx: &mut TestAppContext) {
    let (r, cx) = start(cx);
    let mut meta = domain::ConversationMeta::new(cid("C2"));
    meta.name = Some(Arc::from("renamed"));
    assert!(drawn_by(&r, cx, ProviderEvent::ConversationMetaChanged(meta)) > 0);
    // A topic change is not shown by the timeline.
    let mut meta = domain::ConversationMeta::new(cid("C2"));
    meta.topic = Some(Arc::from("a topic"));
    assert_eq!(
        drawn_by(&r, cx, ProviderEvent::ConversationMetaChanged(meta)),
        0
    );
}

#[gpui::test]
async fn a_custom_emoji_arriving_draws_the_reaction(cx: &mut TestAppContext) {
    let (r, cx) = start(cx);
    let url = RemoteUrl(Arc::from("https://example.com/emoji/party.gif"));
    r.env.providers[0].add_file(url.clone(), vec![0]);
    r.env.providers[0].add_custom_emoji(CustomEmoji {
        shortcode: Arc::from("party"),
        image: ImageRef::Provider(url),
    });
    assert!(drawn_by(&r, cx, ProviderEvent::CustomEmojiChanged) > 0);
}

#[gpui::test]
async fn going_offline_draws_the_timeline(cx: &mut TestAppContext) {
    let (r, cx) = start(cx);
    assert!(drawn_by(&r, cx, ProviderEvent::Disconnected) > 0);
    r.session.read_with(cx, |s, _| {
        assert!(components::TimelineSource::offline(s));
    });
}

#[gpui::test]
async fn a_failed_history_page_draws_the_timeline(cx: &mut TestAppContext) {
    let (r, cx) = start(cx);
    let p = r.env.providers[0].clone();
    p.hold(Op::History);
    p.fail_next(Op::History, ProviderError::Other("boom".into()));
    r.session.update(cx, |s, cx| s.open(cid("C2"), cx));
    r.timeline
        .update(cx, |t, cx| t.set_conversation(cid("C2"), cx));
    settle(cx);
    let window_rev = |r: &Rig, cx: &mut VisualTestContext| {
        r.session.read_with(cx, |s, _| {
            s.state().windows.get(&cid("C2")).map(|w| w.revision())
        })
    };
    let shown = |r: &Rig, cx: &mut VisualTestContext| {
        r.session
            .read_with(cx, |s, _| components::TimelineSource::shown_rev(s))
    };
    let (before, rev, shown_before) = (renders(&r, cx), window_rev(&r, cx), shown(&r, cx));
    p.release();
    settle(cx);
    r.session
        .read_with(cx, |s, _| assert!(s.history_failed(&cid("C2"))));
    // The failure leaves the window alone: the draw comes from the revision
    // the session bumped for it.
    assert_eq!(window_rev(&r, cx), rev, "the window is untouched");
    assert!(
        shown(&r, cx) > shown_before,
        "the failure bumped the revision"
    );
    assert!(renders(&r, cx) > before);
}

fn report(url: Option<&RemoteUrl>) -> FileRef {
    FileRef {
        id: FileId(Arc::from("F1")),
        name: Arc::from("report.pdf"),
        title: None,
        mime: Arc::from("application/pdf"),
        size: 3,
        kind: FileKind::Pdf,
        thumbs: Arc::from([]),
        animated: [].into(),
        download: url.cloned(),
        preview: None,
        video: None,
        tombstone: false,
        lines: None,
        ext: ProviderExt::none(),
    }
}

#[gpui::test]
async fn a_file_error_and_its_dismissal_draw_the_timeline(cx: &mut TestAppContext) {
    let (r, cx) = start(cx);
    let before = renders(&r, cx);
    // A file with nothing to download is a notice under the list.
    r.session.update(cx, |s, cx| s.download(&report(None), cx));
    settle(cx);
    assert!(r.session.read_with(cx, |s, _| {
        components::TimelineSource::file_notice(s).is_some()
    }));
    assert!(renders(&r, cx) > before, "the notice draws");
    let before = renders(&r, cx);
    r.session.update(cx, |s, cx| {
        components::TimelineSource::dismiss_file_notice(s, cx)
    });
    settle(cx);
    assert!(r.session.read_with(cx, |s, _| {
        components::TimelineSource::file_notice(s).is_none()
    }));
    assert!(renders(&r, cx) > before, "dismissing it draws");
}

#[gpui::test]
async fn a_live_call_update_draws_the_timeline(cx: &mut TestAppContext) {
    let (r, cx) = start(cx);
    let call = domain::LiveCall {
        id: domain::LiveCallId(Arc::from("H1")),
        conversation: cid("C1"),
        participants: vec![uid("u2")].into(),
        started: 0,
        created_by: Some(uid("u2")),
        is_dm: false,
        webinar: None,
        thread: None,
        invited: Default::default(),
        declined: Default::default(),
    };
    assert!(drawn_by(&r, cx, ProviderEvent::LiveCallUpdated(call)) > 0);
}

#[gpui::test]
async fn opening_and_closing_a_thread_draws_the_timeline(cx: &mut TestAppContext) {
    let (r, cx) = start(cx);
    let root = mid("C1", "2.000000");
    let before = renders(&r, cx);
    r.session
        .update(cx, |s, cx| s.open_thread(root.clone(), cx));
    settle(cx);
    assert!(renders(&r, cx) > before, "the open root reads as selected");
    let before = renders(&r, cx);
    r.session.update(cx, |s, cx| s.close_thread(root, cx));
    settle(cx);
    assert!(renders(&r, cx) > before, "and not any more");
}

#[gpui::test]
async fn a_link_preview_arriving_draws_the_timeline(cx: &mut TestAppContext) {
    let (r, cx) = start(cx);
    let notify = parla::session::session_notifier(r.session.downgrade());
    let before = renders(&r, cx);
    cx.update(|_, cx| notify(cx));
    settle(cx);
    assert!(renders(&r, cx) > before);
}

#[gpui::test]
async fn collapsing_and_expanding_previews_draws_the_timeline(cx: &mut TestAppContext) {
    let (r, cx) = start(cx);
    let set = |r: &Rig, cx: &mut VisualTestContext, collapsed: bool| {
        let before = renders(r, cx);
        r.session.update(cx, |s, cx| {
            s.set_previews_collapsed(cid("C1"), collapsed, cx)
        });
        settle(cx);
        renders(r, cx) - before
    };
    assert!(set(&r, cx, true) > 0, "collapse draws");
    assert!(r.timeline.read_with(cx, |t, _| t.previews_collapsed()));
    // The same write again changes nothing, so nothing draws.
    assert_eq!(set(&r, cx, true), 0, "no change, no draw");
    assert!(set(&r, cx, false) > 0, "expand draws");
    assert!(!r.timeline.read_with(cx, |t, _| t.previews_collapsed()));
    // Another conversation's flag is not this timeline's business.
    let before = renders(&r, cx);
    r.session
        .update(cx, |s, cx| s.set_previews_collapsed(cid("C2"), true, cx));
    settle(cx);
    assert_eq!(renders(&r, cx) - before, 0);
}

/// GPUI cannot redraw one list row, so the timeline draws each frame of an
/// arriving row, and none once the row arrived.
#[gpui::test]
async fn an_arriving_message_draws_the_timeline_only_while_its_row_moves(cx: &mut TestAppContext) {
    let (r, cx) = start(cx);
    // The app follows the host's "Reduce motion"; this test needs motion.
    cx.update(|_, cx| {
        components::set_motion(cx, components::Motion::Live);
        cx.set_reduce_motion(false);
    });
    let m = Message::new(mid("C1", "3.000000"), Some(uid("u2")), Arc::from("hello"));
    r.env.providers[0].push_event(ProviderEvent::MessagePosted(m));
    settle_until(cx, |cx| r.timeline.read_with(cx, |t, _| t.motions() == 1));
    // GPUI Fast draws a view inside a list by drawing the list's view, so the
    // timeline draws once per frame while the row moves, and no longer.
    let frame = |cx: &mut VisualTestContext| {
        cx.executor()
            .advance_clock(std::time::Duration::from_millis(30));
        cx.update(|w, cx| {
            w.simulate_next_frame(cx);
        });
        cx.run_until_parked();
    };
    let before = renders(&r, cx);
    for _ in 0..4 {
        frame(cx);
    }
    let moving = renders(&r, cx) - before;
    assert!((1..=4).contains(&moving), "a draw per frame, got {moving}");
    for _ in 0..4 {
        frame(cx);
    }
    let after = renders(&r, cx);
    for _ in 0..4 {
        frame(cx);
    }
    assert_eq!(renders(&r, cx), after, "nothing draws once the row arrived");
    r.timeline.read_with(cx, |t, _| assert_eq!(t.motions(), 0));
}

#[gpui::test]
async fn a_new_reaction_pops_to_full_size_on_its_row_only(cx: &mut TestAppContext) {
    let (r, cx) = start(cx);
    let remeasured =
        |r: &Rig, cx: &mut VisualTestContext| r.timeline.read_with(cx, |t, _| t.remeasured_rows());
    let animating = |r: &Rig, cx: &mut VisualTestContext| {
        r.timeline.read_with(cx, |t, cx| t.animating_reactions(cx))
    };
    // The OS "reduce motion" of the machine running the test must not decide.
    cx.update(|_, cx| {
        components::set_motion(cx, components::Motion::Live);
        cx.set_reduce_motion(false);
    });
    assert_eq!(animating(&r, cx), vec![]);
    r.env.providers[0].push_event(ProviderEvent::ReactionChanged {
        id: mid("C1", "2.000000"),
        emoji: EmojiRef {
            shortcode: Arc::from("eyes"),
            unicode: Some(Arc::from("\u{1F440}")),
            skin_tone: None,
        },
        user: uid("u2"),
        added: true,
    });
    settle(cx);
    assert_eq!(
        animating(&r, cx),
        vec![(mid("C1", "2.000000"), "eyes".to_string())]
    );
    let measured = remeasured(&r, cx);
    cx.executor()
        .advance_clock(themes::metrics::DURATION_BASE + std::time::Duration::from_millis(1));
    settle(cx);
    cx.update(|w, cx| {
        w.refresh();
        w.draw(cx).clear(cx);
    });
    let pill = cx.debug_bounds("reaction-eyes").expect("the new pill");
    assert_eq!(pill.size.height, themes::metrics::SPACE_8);
    assert_eq!(animating(&r, cx), vec![]);
    assert_eq!(remeasured(&r, cx), measured);
}
