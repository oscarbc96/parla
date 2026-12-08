//! The emoji picker and custom emoji in the browser app: the shared picker
//! opens from a message (add reaction), the composer and the thread composer;
//! a pick reacts or inserts; recent emoji lead the Recent row (bounded); and
//! the workspace's custom emoji, loaded through the shared effects, show in the
//! picker and on reactions. Custom emoji follow the provider's capability.

use std::sync::Arc;

use components::{
    Composer, ComposerSource, EmojiPicker, PickerTab, ThreadPanel, Timeline, TimelineSource,
};
use domain::test_support::Op;
use domain::test_support::{Call, FakeProvider, cid, conv, member, mid, uid};
use domain::{
    Capabilities, ChatProvider, CustomEmoji, EmojiRef, ImageRef, Message, ProviderError,
    ProviderEvent,
};
use gpui::{AppContext as _, Entity, TestAppContext, VisualTestContext};
use parla_web::{Route, Shell, WebSession};

struct Rig {
    shell: Entity<Shell>,
    session: Entity<WebSession>,
    fake: Arc<FakeProvider>,
}

fn caps(custom: bool) -> Capabilities {
    Capabilities {
        custom_emoji: custom,
        threads: true,
        ..Capabilities::default()
    }
}

fn party() -> CustomEmoji {
    CustomEmoji {
        shortcode: Arc::from("party"),
        image: ImageRef::Web(Arc::from("https://img.example.com/party.png")),
    }
}

fn std_emoji(code: &str, glyph: &str) -> EmojiRef {
    EmojiRef {
        shortcode: Arc::from(code),
        unicode: Some(Arc::from(glyph)),
        skin_tone: None,
    }
}

fn custom_ref() -> EmojiRef {
    EmojiRef {
        shortcode: Arc::from("party"),
        unicode: None,
        skin_tone: None,
    }
}

fn messages() -> Vec<Message> {
    let mut root = Message::new(mid("c1", "1.000001"), Some(uid("u2")), Arc::from("root"));
    root.reply_count = 1;
    root.latest_reply = Some(domain::MessageTs(Arc::from("1.000002")));
    root.reply_users = Arc::from(vec![uid("u2")]);
    let mut reply = Message::new(mid("c1", "1.000002"), Some(uid("u2")), Arc::from("reply"));
    reply.thread_root = Some(domain::MessageTs(Arc::from("1.000001")));
    let mut other = Message::new(mid("c1", "1.000003"), Some(uid("u2")), Arc::from("other"));
    other.reactions = Arc::from(vec![domain::Reaction {
        emoji: custom_ref(),
        count: 1,
        users: Arc::from(vec![uid("u2")]),
        me: false,
    }]);
    vec![root, reply, other]
}

fn rig(cx: &mut TestAppContext, c: Capabilities) -> (Rig, &mut VisualTestContext) {
    cx.update(|cx| {
        themes::init_default(cx);
        components::init(cx);
        i18n::gpui::add_catalog(cx, parla_web::catalog());
    });
    let p = FakeProvider::new("w1", uid("u1")).with_capabilities(c);
    p.add_member(member("u1", "Ana"));
    p.add_member(member("u2", "Bruno"));
    p.add_conversation(conv("c1", "general"));
    p.add_messages(&cid("c1"), messages());
    p.add_custom_emoji(party());
    let fake = Arc::new(p);
    let provider: Arc<dyn ChatProvider> = fake.clone();
    let session = cx.new(|cx| WebSession::start(provider, cx));
    cx.run_until_parked();
    fake.push_event(ProviderEvent::Connected { reconnect: false });
    cx.run_until_parked();
    let s = session.clone();
    let (shell, cx) = cx.add_window_view(|window, cx| Shell::new(s, "w1".into(), window, cx));
    shell.update(cx, |s, cx| {
        s.set_route(
            &Route::Conversation {
                ws: "w1".into(),
                conv: "c1".into(),
            },
            cx,
        )
    });
    cx.run_until_parked();
    cx.draw(
        gpui::point(gpui::px(0.), gpui::px(0.)),
        gpui::size(gpui::px(1400.), gpui::px(800.)),
        |_, _| gpui::div(),
    );
    (
        Rig {
            shell,
            session,
            fake,
        },
        cx,
    )
}

fn timeline(r: &Rig, cx: &mut VisualTestContext) -> Entity<Timeline<WebSession>> {
    r.shell.read_with(cx, |s, _| s.timeline().cloned().unwrap())
}

fn composer(r: &Rig, cx: &mut VisualTestContext) -> Entity<Composer<WebSession>> {
    r.shell.read_with(cx, |s, _| s.composer().cloned().unwrap())
}

fn open_message_picker(r: &Rig, cx: &mut VisualTestContext) -> Entity<EmojiPicker> {
    let t = timeline(r, cx);
    t.update_in(cx, |t, w, cx| t.open_picker(mid("c1", "1.000003"), w, cx));
    cx.run_until_parked();
    t.read_with(cx, |t, _| t.picker().cloned())
        .expect("the picker opened")
}

fn reacts(f: &FakeProvider) -> Vec<(String, bool)> {
    f.calls()
        .iter()
        .filter_map(|c| match c {
            Call::React { emoji, add, .. } => Some((emoji.shortcode.to_string(), *add)),
            _ => None,
        })
        .collect()
}

fn focused(cx: &mut VisualTestContext, h: gpui::FocusHandle) -> bool {
    cx.update(|w, _| h.is_focused(w))
}

#[gpui::test]
fn the_custom_emoji_capability_is_offered_and_loads_one_more_call(cx: &mut TestAppContext) {
    let (off, c1) = rig(cx, caps(false));
    let base = off.fake.request_count();
    let loaded_off = off
        .session
        .read_with(c1, |s, _| TimelineSource::custom_emoji(s).len());
    assert_eq!(loaded_off, 0);
    // Same bootstrap with the capability: exactly one more provider call.
    let (on, c2) = rig(cx, caps(true));
    assert_eq!(on.fake.request_count(), base + 1);
    assert!(
        on.session
            .read_with(c2, |s, _| TimelineSource::capabilities(s).custom_emoji)
    );
    let all = on
        .session
        .read_with(c2, |s, _| TimelineSource::custom_emoji(s));
    assert_eq!(all.len(), 1);
    assert_eq!(&*all[0].shortcode, "party");
}

#[gpui::test]
fn a_custom_emoji_is_offered_by_name_and_picking_it_reacts_with_that_name(cx: &mut TestAppContext) {
    let (r, cx) = rig(cx, caps(true));
    let p = open_message_picker(&r, cx);
    assert!(p.read_with(cx, |p, _| p.tabs().contains(&PickerTab::Custom)));
    p.update(cx, |p, cx| p.select_tab(PickerTab::Custom, cx));
    let found = p.read_with(cx, |p, _| p.results());
    assert_eq!(found.len(), 1);
    assert_eq!(&*found[0].shortcode, "party");
    assert!(found[0].unicode.is_none(), "a custom emoji has no glyph");
    // Search by name finds it, and picking it reacts with that name.
    cx.simulate_input("party");
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    assert_eq!(reacts(&r.fake), [("party".to_string(), true)]);
}

#[gpui::test]
fn a_custom_emoji_can_be_picked_into_the_composer_by_name(cx: &mut TestAppContext) {
    let (r, cx) = rig(cx, caps(true));
    let b = cx.debug_bounds("composer-emoji").expect("the button");
    cx.simulate_click(b.center(), gpui::Modifiers::none());
    cx.run_until_parked();
    cx.simulate_input("party");
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    assert_eq!(
        composer(&r, cx).read_with(cx, |c, cx| c.text(cx).to_string()),
        ":party:"
    );
}

#[gpui::test]
fn without_the_capability_there_is_no_custom_tab(cx: &mut TestAppContext) {
    let (r, cx) = rig(cx, caps(false));
    let p = open_message_picker(&r, cx);
    assert!(!p.read_with(cx, |p, _| p.tabs().contains(&PickerTab::Custom)));
}

#[gpui::test]
fn picking_from_add_reaction_reacts_and_escape_keeps_the_keyboard(cx: &mut TestAppContext) {
    let (r, cx) = rig(cx, caps(true));
    let p = open_message_picker(&r, cx);
    cx.simulate_input("tada");
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    assert!(
        timeline(&r, cx).read_with(cx, |t, _| t.picker().is_none()),
        "picking closes the picker"
    );
    assert_eq!(reacts(&r.fake), [("tada".to_string(), true)]);
    drop(p);
    // Escape closes it without reacting, and the keyboard is not lost.
    let _p = open_message_picker(&r, cx);
    cx.simulate_keystrokes("escape");
    cx.run_until_parked();
    assert!(timeline(&r, cx).read_with(cx, |t, _| t.picker().is_none()));
    assert_eq!(reacts(&r.fake).len(), 1);
    // `Timeline::open_picker` hands the keyboard back to the timeline's own handle.
    let h = timeline(&r, cx).read_with(cx, gpui::Focusable::focus_handle);
    assert!(focused(cx, h), "focus returns to the timeline itself");
}

#[gpui::test]
fn the_composer_button_inserts_the_pick_and_escape_returns_to_the_composer(
    cx: &mut TestAppContext,
) {
    let (r, cx) = rig(cx, caps(true));
    cx.run_until_parked();
    let b = cx.debug_bounds("composer-emoji").expect("the button");
    cx.simulate_click(b.center(), gpui::Modifiers::none());
    cx.run_until_parked();
    let c = composer(&r, cx);
    assert!(c.read_with(cx, |c, _| c.emoji_picker().is_some()));
    cx.simulate_input("tada");
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    assert!(c.read_with(cx, |c, _| c.emoji_picker().is_none()));
    assert_eq!(c.read_with(cx, |c, cx| c.text(cx).to_string()), "\u{1F389}");
    // Escape closes it and puts the keyboard back in the composer.
    c.update_in(cx, |c, w, cx| c.toggle_emoji_picker(w, cx));
    cx.run_until_parked();
    assert!(c.read_with(cx, |c, _| c.emoji_picker().is_some()));
    cx.simulate_keystrokes("escape");
    cx.run_until_parked();
    assert!(c.read_with(cx, |c, _| c.emoji_picker().is_none()));
    let h = c.read_with(cx, gpui::Focusable::focus_handle);
    assert!(focused(cx, h));
}

#[gpui::test]
fn the_thread_composer_gets_its_own_pick(cx: &mut TestAppContext) {
    let (r, cx) = rig(cx, caps(true));
    let b = cx
        .debug_bounds("thread-open-1.000001")
        .expect("reply count");
    cx.simulate_click(b.center(), gpui::Modifiers::none());
    cx.run_until_parked();
    let panel: Entity<ThreadPanel<WebSession>> = r
        .shell
        .read_with(cx, |s, _| s.thread_panel().cloned())
        .expect("the thread opened");
    let tc = panel.read_with(cx, |p, _| p.composer().clone());
    tc.update_in(cx, |c, w, cx| c.toggle_emoji_picker(w, cx));
    cx.run_until_parked();
    cx.simulate_input("tada");
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    assert_eq!(
        tc.read_with(cx, |c, cx| c.text(cx).to_string()),
        "\u{1F389}"
    );
    assert_eq!(
        composer(&r, cx).read_with(cx, |c, cx| c.text(cx).to_string()),
        ""
    );
    // Escape closes the picker and leaves the keyboard in the thread composer.
    tc.update_in(cx, |c, w, cx| c.toggle_emoji_picker(w, cx));
    cx.run_until_parked();
    cx.simulate_keystrokes("escape");
    cx.run_until_parked();
    assert!(tc.read_with(cx, |c, _| c.emoji_picker().is_none()));
    let h = tc.read_with(cx, gpui::Focusable::focus_handle);
    assert!(focused(cx, h));
}

#[gpui::test]
fn recent_emoji_lead_the_row_without_repeats_and_are_bounded(cx: &mut TestAppContext) {
    let (r, cx) = rig(cx, caps(true));
    r.session.update(cx, |s, cx| {
        ComposerSource::emoji_used(s, std_emoji("tada", "\u{1F389}"), cx);
        ComposerSource::emoji_used(s, std_emoji("rocket", "\u{1F680}"), cx);
        ComposerSource::emoji_used(s, std_emoji("tada", "\u{1F389}"), cx);
    });
    cx.run_until_parked();
    let rec = r
        .session
        .read_with(cx, |s, _| TimelineSource::recent_emoji(s));
    let names: Vec<_> = rec.iter().map(|e| e.shortcode.to_string()).collect();
    assert_eq!(names, ["tada", "rocket"]);
    // The picker's Recent row shows them.
    let p = open_message_picker(&r, cx);
    assert_eq!(p.read_with(cx, |p, _| p.recent()).len(), 2);
    // Many distinct picks stay within the cap.
    r.session.update(cx, |s, cx| {
        for i in 0..80 {
            let e = EmojiRef {
                shortcode: Arc::from(format!("c{i}")),
                unicode: None,
                skin_tone: None,
            };
            ComposerSource::emoji_used(s, e, cx);
        }
    });
    cx.run_until_parked();
    let n = r
        .session
        .read_with(cx, |s, _| components::ComposerSource::recent_emoji(s).len());
    assert_eq!(n, 36);
}

#[gpui::test]
fn reacting_counts_as_using_the_emoji(cx: &mut TestAppContext) {
    let (r, cx) = rig(cx, caps(true));
    r.session.update(cx, |s, cx| {
        TimelineSource::react(
            s,
            mid("c1", "1.000003"),
            std_emoji("tada", "\u{1F389}"),
            true,
            cx,
        )
    });
    cx.run_until_parked();
    let rec = r
        .session
        .read_with(cx, |s, _| TimelineSource::recent_emoji(s));
    assert_eq!(rec.first().map(|e| &*e.shortcode), Some("tada"));
}

fn recent_names(r: &Rig, cx: &mut VisualTestContext) -> Vec<String> {
    r.session.read_with(cx, |s, _| {
        TimelineSource::recent_emoji(s)
            .iter()
            .map(|e| e.shortcode.to_string())
            .collect()
    })
}

fn custom_names(r: &Rig, cx: &mut VisualTestContext) -> Vec<String> {
    let mut v: Vec<String> = r.session.read_with(cx, |s, _| {
        TimelineSource::custom_emoji(s)
            .iter()
            .map(|e| e.shortcode.to_string())
            .collect()
    });
    v.sort();
    v
}

fn extra(name: &str) -> CustomEmoji {
    CustomEmoji {
        shortcode: Arc::from(name),
        image: ImageRef::Web(Arc::from("https://img.example.com/x.png")),
    }
}

#[gpui::test]
fn a_composer_pick_records_a_recent(cx: &mut TestAppContext) {
    let (r, cx) = rig(cx, caps(true));
    assert!(recent_names(&r, cx).is_empty());
    let b = cx.debug_bounds("composer-emoji").expect("the button");
    cx.simulate_click(b.center(), gpui::Modifiers::none());
    cx.run_until_parked();
    cx.simulate_input("tada");
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    assert_eq!(recent_names(&r, cx), ["tada"]);
}

#[gpui::test]
fn a_custom_emoji_changed_event_loads_the_list_again(cx: &mut TestAppContext) {
    let (r, cx) = rig(cx, caps(true));
    assert_eq!(custom_names(&r, cx), ["party"]);
    let before = r.fake.request_count();
    r.fake.add_custom_emoji(extra("hooray"));
    r.fake.push_event(ProviderEvent::CustomEmojiChanged);
    cx.run_until_parked();
    assert_eq!(r.fake.request_count(), before + 1);
    assert_eq!(custom_names(&r, cx), ["hooray", "party"]);
}

#[gpui::test]
fn a_burst_of_changes_during_a_load_costs_one_more_call_and_keeps_the_last(
    cx: &mut TestAppContext,
) {
    let (r, cx) = rig(cx, caps(true));
    let before = r.fake.request_count();
    r.fake.hold(Op::CustomEmoji);
    for _ in 0..20 {
        r.fake.push_event(ProviderEvent::CustomEmojiChanged);
    }
    cx.run_until_parked();
    // One request is in flight; the burst did not start 20.
    assert_eq!(r.fake.request_count(), before + 1);
    // The list changes while the first answer is on its way (its snapshot is old).
    r.fake.add_custom_emoji(extra("hooray"));
    r.fake.release();
    cx.run_until_parked();
    // Exactly one follow-up, and the state is the last request's.
    assert_eq!(r.fake.request_count(), before + 2);
    assert_eq!(custom_names(&r, cx), ["hooray", "party"]);
}

#[gpui::test]
fn a_failed_load_keeps_the_list_and_the_next_change_or_reconnect_loads_again(
    cx: &mut TestAppContext,
) {
    let (r, cx) = rig(cx, caps(true));
    r.fake.add_custom_emoji(extra("hooray"));
    r.fake
        .fail_next(Op::CustomEmoji, ProviderError::Unsupported);
    r.fake.push_event(ProviderEvent::CustomEmojiChanged);
    cx.run_until_parked();
    assert_eq!(custom_names(&r, cx), ["party"], "a failure leaves the list");
    // The next change event loads again.
    r.fake.push_event(ProviderEvent::CustomEmojiChanged);
    cx.run_until_parked();
    assert_eq!(custom_names(&r, cx), ["hooray", "party"]);
    // After a failure, a reconnect loads again too.
    r.fake.add_custom_emoji(extra("wave"));
    r.fake
        .fail_next(Op::CustomEmoji, ProviderError::Unsupported);
    r.fake.push_event(ProviderEvent::CustomEmojiChanged);
    cx.run_until_parked();
    assert_eq!(custom_names(&r, cx), ["hooray", "party"]);
    r.fake
        .push_event(ProviderEvent::Connected { reconnect: true });
    cx.run_until_parked();
    assert_eq!(custom_names(&r, cx), ["hooray", "party", "wave"]);
}

#[gpui::test]
fn recent_emoji_are_gone_after_sign_out_or_an_ended_session(cx: &mut TestAppContext) {
    let (r, cx) = rig(cx, caps(true));
    r.session.update(cx, |s, cx| {
        ComposerSource::emoji_used(s, std_emoji("tada", "\u{1F389}"), cx)
    });
    cx.run_until_parked();
    assert_eq!(recent_names(&r, cx), ["tada"]);
    drop(r.session.update(cx, |s, cx| s.teardown(cx)));
    assert!(recent_names(&r, cx).is_empty(), "sign-out");
    r.session.update(cx, |s, cx| {
        ComposerSource::emoji_used(s, std_emoji("tada", "\u{1F389}"), cx)
    });
    cx.run_until_parked();
    assert_eq!(recent_names(&r, cx), ["tada"]);
    drop(r.session.update(cx, |s, cx| s.session_gone(cx)));
    assert!(recent_names(&r, cx).is_empty(), "session ended");
}
