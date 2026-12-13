//! The status emoji beside a person's name: the mark helper and the sidebar
//! direct message rows.

use std::collections::HashSet;
use std::sync::Arc;
use std::time::Duration;

use components::status_mark::{StatusMark, earliest_expiry, user_status};
use components::{Sidebar, SidebarRow, SidebarSource, build_rows};
use domain::test_support::{member, uid};
use domain::{
    Conversation, ConversationId, ConversationKind, EmojiRef, FixedNow, ProviderExt, Status,
    WorkspaceState,
};
use gpui::{App, AppContext as _, TestAppContext};
use jiff::Timestamp;
use settings::{SidebarSettings, WorkspaceKey};

/// 2026-11-15 10:00:00 UTC.
const NOW: i64 = 1_794_736_800;

fn status(glyph: Option<&str>, text: &str, expires: Option<i64>) -> Status {
    Status {
        emoji: Some(EmojiRef {
            shortcode: "x".into(),
            unicode: glyph.map(Into::into),
            skin_tone: None,
        }),
        text: Arc::from(text),
        expires,
    }
}

#[test]
fn a_mark_needs_a_unicode_glyph_and_keeps_the_text_for_the_tooltip() {
    let m = StatusMark::new(Some(&status(Some("🎧"), " Focus ", None))).expect("a mark");
    assert_eq!(&*m.glyph, "🎧");
    assert_eq!(m.text.as_deref(), Some("Focus"), "the text is the tooltip");
    assert_eq!(&*m.label(), "Focus", "the accessible label is the text");
    let blank = StatusMark::new(Some(&status(Some("🎧"), "  ", None))).unwrap();
    assert!(blank.text.is_none(), "no tooltip for a blank text");
    assert_eq!(
        &*blank.label(),
        "🎧",
        "the glyph labels a mark without text"
    );
    assert!(StatusMark::new(Some(&status(None, "Focus", None))).is_none());
    let text_only = Status {
        emoji: None,
        text: Arc::from("Out"),
        expires: None,
    };
    assert!(StatusMark::new(Some(&text_only)).is_none());
    assert!(StatusMark::new(None).is_none());
}

#[test]
fn a_mark_expires_and_the_earliest_expiry_ignores_gone_ones() {
    let soon = StatusMark::new(Some(&status(Some("a"), "", Some(NOW + 10)))).unwrap();
    let late = StatusMark::new(Some(&status(Some("b"), "", Some(NOW + 100)))).unwrap();
    let gone = StatusMark::new(Some(&status(Some("c"), "", Some(NOW - 1)))).unwrap();
    let never = StatusMark::new(Some(&status(Some("d"), "", None))).unwrap();
    assert!(soon.visible(NOW) && never.visible(NOW) && !gone.visible(NOW));
    assert!(!soon.visible(NOW + 10), "ends at its expiry");
    let all = [late.clone(), gone, never, soon];
    assert_eq!(earliest_expiry(all.iter(), NOW), Some(NOW + 10));
    assert_eq!(earliest_expiry([late].iter(), NOW + 100), None);
}

#[test]
fn the_member_status_wins_over_the_profile_status() {
    let mut s = WorkspaceState::new(WorkspaceKey::new("fake", "w1"), 200);
    let mut m = member("u1", "Ana");
    m.status = None;
    s.members.insert(m.id.clone(), m);
    s.profiles.insert(
        uid("u1"),
        domain::Profile {
            user: uid("u1"),
            display_name: Arc::from("Ana"),
            real_name: Arc::from("Ana"),
            title: None,
            pronouns: None,
            tz: None,
            status: Some(status(Some("📚"), "Reading", None)),
            email: None,
            phone: None,
            fields: vec![],
            image: None,
            is_bot: false,
            deleted: false,
        },
    );
    assert_eq!(&*user_status(&s, &uid("u1")).unwrap().text, "Reading");
    s.members.get_mut(&uid("u1")).unwrap().status = Some(status(Some("🎧"), "Focus", None));
    assert_eq!(&*user_status(&s, &uid("u1")).unwrap().text, "Focus");
}

struct Src {
    rows: Vec<SidebarRow>,
}

impl SidebarSource for Src {
    fn rows(&self, _cx: &App) -> Vec<SidebarRow> {
        self.rows.clone()
    }
    fn open(&mut self, _id: ConversationId, _cx: &mut App) {}
}

fn conv(id: &str, kind: ConversationKind, name: &str, peer: Option<&str>) -> Conversation {
    Conversation {
        id: ConversationId(Arc::from(id)),
        kind,
        name: Arc::from(name),
        peer: peer.map(uid),
        is_member: true,
        is_archived: false,
        is_open: true,
        is_muted: false,
        last_read: None,
        latest: None,
        unread: false,
        mentions: 0,
        thread_mentions: 0,
        participants: Arc::from([]),
        member_ids: Arc::from([]),
        topic: Default::default(),
        member_count: None,
        purpose: Default::default(),
        ext: ProviderExt::none(),
    }
}

/// A channel and one DM with `name` whose peer has `st`.
fn rows(name: &str, st: Option<Status>) -> Vec<SidebarRow> {
    let mut s = WorkspaceState::new(WorkspaceKey::new("fake", "w1"), 200);
    for c in [
        conv("C1", ConversationKind::Channel, "general", None),
        conv("D1", ConversationKind::Direct, "", Some("u1")),
    ] {
        s.conversations.insert(c.id.clone(), c);
    }
    let mut m = member("u1", name);
    m.status = st;
    s.members.insert(m.id.clone(), m);
    build_rows(
        &s,
        None,
        &SidebarSettings::default(),
        &HashSet::new(),
        &crate::common::en(),
    )
}

fn mount(cx: &mut TestAppContext, rows: Vec<SidebarRow>) -> &mut gpui::VisualTestContext {
    cx.update(|cx| {
        themes::init_default(cx);
        components::init(cx);
        components::set_now(cx, Arc::new(FixedNow(Timestamp::from_second(NOW).unwrap())));
    });
    let src = cx.new(|_| Src { rows });
    let (_view, vcx) = cx.add_window_view(move |_w, cx| Sidebar::new(src, cx));
    vcx.run_until_parked();
    vcx.update(|w, cx| w.draw(cx).clear(cx));
    vcx
}

// Rows: Channels header (0), general (1), Direct messages header (2), DM (3).
const DM: usize = 3;

#[gpui::test]
fn a_direct_message_shows_its_peers_status_and_a_channel_never_does(cx: &mut TestAppContext) {
    let vcx = mount(cx, rows("Ana", Some(status(Some("🎧"), "Focus", None))));
    assert!(vcx.debug_bounds(&format!("sidebar-status-{DM}")).is_some());
    assert!(vcx.debug_bounds("sidebar-status-1").is_none());
    let label = vcx.debug_bounds(&format!("sidebar-label-{DM}")).unwrap();
    let mark = vcx.debug_bounds(&format!("sidebar-status-{DM}")).unwrap();
    assert!(mark.left() >= label.right(), "the glyph follows the name");
}

#[gpui::test]
fn an_expired_or_glyphless_status_shows_nothing(cx: &mut TestAppContext) {
    let vcx = mount(
        cx,
        rows("Ana", Some(status(Some("🎧"), "Focus", Some(NOW - 5)))),
    );
    assert!(vcx.debug_bounds(&format!("sidebar-status-{DM}")).is_none());
}

#[gpui::test]
fn a_status_without_a_unicode_glyph_shows_nothing(cx: &mut TestAppContext) {
    let vcx = mount(cx, rows("Ana", Some(status(None, "Focus", None))));
    assert!(vcx.debug_bounds(&format!("sidebar-status-{DM}")).is_none());
}

#[gpui::test]
fn a_long_name_cuts_before_the_glyph_which_stays_in_the_row(cx: &mut TestAppContext) {
    let name = "Very Long Person Name ".repeat(20);
    let vcx = mount(cx, rows(&name, Some(status(Some("🎧"), "Focus", None))));
    let row = vcx.debug_bounds(&format!("sidebar-row-D1")).expect("row");
    let label = vcx.debug_bounds(&format!("sidebar-label-{DM}")).unwrap();
    let mark = vcx
        .debug_bounds(&format!("sidebar-status-{DM}"))
        .expect("the glyph stays");
    assert!(mark.right() <= row.right(), "{mark:?} outside {row:?}");
    assert!(
        label.right() <= mark.left(),
        "the name cuts before the glyph"
    );
    assert!(label.size.height < gpui::px(40.0), "one line only");
}

#[gpui::test]
fn the_row_draws_again_without_the_status_when_it_expires(cx: &mut TestAppContext) {
    let vcx = mount(
        cx,
        rows("Ana", Some(status(Some("🎧"), "", Some(NOW + 60)))),
    );
    assert!(vcx.debug_bounds(&format!("sidebar-status-{DM}")).is_some());
    vcx.update(|_, cx| {
        components::set_now(
            cx,
            Arc::new(FixedNow(Timestamp::from_second(NOW + 61).unwrap())),
        )
    });
    vcx.executor().advance_clock(Duration::from_secs(61));
    vcx.run_until_parked();
    vcx.update(|w, cx| w.draw(cx).clear(cx));
    assert!(vcx.debug_bounds(&format!("sidebar-status-{DM}")).is_none());
}
