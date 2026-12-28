//! The browser timeline reads messages with the session's provider parser,
//! like the desktop, and offers no button it cannot act on.

use std::sync::Arc;

use components::call_card::call_node;
use components::{RichColors, RichTextCx, TimelineSource};
use domain::test_support::{cid, conv, msg, uid};
use domain::{CallCard, CallKind, ChatProvider, ContentParser, Message, RichText};
use gpui::{AppContext as _, Entity, TestAppContext};
use native_web::MemoryKeyValue;
use parla_web::{BootConfig, Resume, Started, WebRoot, WebSession};
use settings::WorkspaceKey;

use crate::support::{fake, flow, no_eraser};

/// Stands for a provider's markup parser; only its identity matters here.
struct Marker;

impl ContentParser for Marker {
    fn parse(&self, m: &Message) -> RichText {
        RichText::plain(&m.text)
    }
}

fn init(cx: &mut TestAppContext) {
    cx.update(|cx| {
        themes::init_default(cx);
        components::init(cx);
        i18n::gpui::add_catalog(cx, parla_web::catalog());
        i18n::gpui::add_catalog(cx, native::catalog());
    });
}

fn start(cx: &mut TestAppContext) -> Entity<WebSession> {
    init(cx);
    let p = fake();
    p.add_conversation(conv("c2", "random"));
    let p: Arc<dyn ChatProvider> = p;
    let s = cx.new(|cx| WebSession::start(p, cx));
    cx.run_until_parked();
    s
}

#[gpui::test]
fn the_timeline_reads_with_the_sessions_parser(cx: &mut TestAppContext) {
    let s = start(cx);
    let marker: Arc<dyn ContentParser> = Arc::new(Marker);
    // Before a provider's parser is set, markup is plain text.
    let parsed = s.read_with(cx, |s, _| {
        TimelineSource::content(s).parse(&msg("c1", "1.000002", "*x*"))
    });
    assert_eq!(parsed, RichText::plain("*x*"));
    s.update(cx, |s, _| s.set_parser(marker.clone()));
    s.read_with(cx, |s, _| {
        // The same parser each time: none is built per frame.
        assert!(Arc::ptr_eq(&TimelineSource::content(s), &marker));
        assert!(Arc::ptr_eq(&TimelineSource::content(s), &marker));
    });
}

#[gpui::test]
fn the_shell_of_a_started_workspace_uses_its_parser(cx: &mut TestAppContext) {
    init(cx);
    let marker: Arc<dyn ContentParser> = Arc::new(Marker);
    let kv = Arc::new(MemoryKeyValue::default());
    let config = BootConfig::from_page(
        Some("embedded"),
        "https://chat.example.com/app/",
        "https://chat.example.com",
    )
    .unwrap();
    let parser = marker.clone();
    let starter: parla_web::Starter = std::rc::Rc::new(move |_, _: &mut gpui::App| {
        let mut started = Started::plain(fake() as Arc<dyn ChatProvider>);
        started.parser = parser.clone();
        gpui::Task::ready(Ok(started))
    });
    let (root, cx) = cx.add_window_view(|window, cx| {
        WebRoot::new(config, flow(kv.clone()), starter, no_eraser(), window, cx)
    });
    root.update(cx, |r, cx| {
        r.resume(Resume::Kept(WorkspaceKey::new("fake", "w1")), cx)
    });
    cx.run_until_parked();
    let shell = root.read_with(cx, |r, _| r.shell().cloned().unwrap());
    let session = shell.read_with(cx, |s, _| s.session().clone());
    session.read_with(cx, |s, _| {
        assert!(Arc::ptr_eq(&TimelineSource::content(s), &marker));
    });
}

#[gpui::test]
fn a_channel_mention_opens_that_conversation(cx: &mut TestAppContext) {
    let s = start(cx);
    s.update(cx, |s, cx| {
        TimelineSource::open_conversation(s, cid("c2"), cx)
    });
    cx.run_until_parked();
    s.read_with(cx, |s, _| assert_eq!(s.selected(), Some(&cid("c2"))));
    // One the workspace does not list is left alone.
    s.update(cx, |s, cx| {
        TimelineSource::open_conversation(s, cid("nope"), cx)
    });
    cx.run_until_parked();
    s.read_with(cx, |s, _| assert_eq!(s.selected(), Some(&cid("c2"))));
}

#[gpui::test]
fn a_call_card_offers_no_join_the_timeline_cannot_do(cx: &mut TestAppContext) {
    let s = start(cx);
    let card = CallCard {
        kind: CallKind::Live,
        title: None,
        join_url: None,
        started: Some(1),
        ended: None,
        participants: Arc::from(vec![uid("u1")]),
        created_by: Some(uid("u1")),
    };
    cx.update(|cx| {
        let theme = themes::ActiveTheme::theme(cx).clone();
        s.read_with(cx, |s, cx| {
            let mut rcx = RichTextCx::new(
                s,
                RichColors::from_theme(&theme),
                i18n::gpui::localizer(cx),
                jiff::tz::TimeZone::UTC,
            );
            rcx.message = Some(msg("c1", "1.000002", "x").id);
            assert_eq!(call_node(&card, &rcx).join, None);
        });
    });
}
