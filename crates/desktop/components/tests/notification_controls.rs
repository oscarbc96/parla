//! the pause menu, the conversation level menu and their marks.
use crate::common;

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;

use components::dnd_menu::{MAX_PAUSE_MINUTES, minutes_until_tomorrow, parse_custom_minutes};
use components::{
    MenuExtra, MenuKind, NotifyControls, NotifyMenu, SendLaterConfig, pause_rows, paused_text,
};
use domain::test_support::{cid, conv};
use domain::{
    ConversationId, ConversationPrefs, DndDay, DndStatus, FixedNow, NotifyLevel, WorkspaceState,
    dnd_ends,
};
use gpui::{AppContext as _, Entity, TestAppContext, VisualTestContext};
use jiff::Timestamp;
use jiff::tz::TimeZone;
use settings::{Clock, WorkspaceKey};

/// 2026-11-15 10:00:00 UTC (a Sunday); 11:00 in Madrid.
const NOW: i64 = 1_794_736_800;

fn madrid() -> TimeZone {
    TimeZone::get("Europe/Madrid").expect("tz")
}

fn zoned(secs: i64) -> jiff::ZonedDateTime {
    Timestamp::from_second(secs)
        .unwrap()
        .to_zoned_datetime(madrid())
}

// Pure parts.

#[test]
fn pause_rows_are_30m_1h_2h_tomorrow_custom() {
    let rows = pause_rows(&zoned(NOW), Clock::H24, &common::en());
    let minutes: Vec<_> = rows.iter().map(|r| r.minutes).collect();
    // Tomorrow 09:00 CET is 22 hours from 11:00 CET.
    assert_eq!(
        minutes,
        [Some(30), Some(60), Some(120), Some(22 * 60), None]
    );
    assert_eq!(rows[0].label, "30 minutes");
    assert_eq!(rows[3].label, "Until tomorrow 09:00");
    assert_eq!(rows[4].label, "Custom...");
}

#[test]
fn until_tomorrow_uses_schedule_zone() {
    // The same instant is 10:00 UTC and 11:00 in Madrid; 09:00 tomorrow is a
    // different distance in each zone.
    assert_eq!(minutes_until_tomorrow(&zoned(NOW)), 22 * 60);
    let utc = Timestamp::from_second(NOW)
        .unwrap()
        .to_zoned_datetime(TimeZone::UTC);
    assert_eq!(minutes_until_tomorrow(&utc), 23 * 60);
    // Tokyo is 19:00: 14 hours to 09:00 tomorrow.
    let tokyo = Timestamp::from_second(NOW)
        .unwrap()
        .to_zoned_datetime(TimeZone::get("Asia/Tokyo").unwrap());
    assert_eq!(minutes_until_tomorrow(&tokyo), 14 * 60);
}

#[test]
fn until_tomorrow_rounds_partial_minutes_up() {
    // 10:59:30 in Madrid: 22h 0m 30s to go is 22h 1m.
    assert_eq!(minutes_until_tomorrow(&zoned(NOW + 3570)), 21 * 60 + 1);
}

#[test]
fn custom_minutes_grammar() {
    for (text, want) in [
        ("45", Some(45)),
        (" 45 ", Some(45)),
        ("90m", Some(90)),
        ("2h", Some(120)),
        ("1h30m", Some(90)),
        ("1H 30M", Some(90)),
        ("0", None),
        ("", None),
        ("abc", None),
        ("1m1h", None),
        ("1h1h", None),
        ("h", None),
        ("5x", None),
        ("-5", None),
        ("1h30", None),
    ] {
        assert_eq!(parse_custom_minutes(text), want, "{text:?}");
    }
    assert_eq!(parse_custom_minutes("168h"), Some(MAX_PAUSE_MINUTES));
    assert_eq!(parse_custom_minutes("169h"), None);
    assert_eq!(parse_custom_minutes("99999999999"), None);
}

#[test]
fn paused_text_names_the_end() {
    let cfg = SendLaterConfig {
        presets: vec![],
        zone: madrid(),
        clock: Clock::H24,
        server: false,
    };
    let l = common::en();
    let snooze = |until| DndStatus {
        snooze_until: Some(until),
        ..Default::default()
    };
    let today = dnd_ends(&snooze(NOW + 1800), NOW, &madrid()).unwrap();
    assert_eq!(today.day, DndDay::Today);
    assert_eq!(
        paused_text(&today, &cfg, &l),
        "Notifications paused until 11:30"
    );
    let tomorrow = dnd_ends(&snooze(NOW + 22 * 3600), NOW, &madrid()).unwrap();
    assert_eq!(
        paused_text(&tomorrow, &cfg, &l),
        "Notifications paused until tomorrow 09:00"
    );
    let later = dnd_ends(&snooze(NOW + 3 * 86_400), NOW, &madrid()).unwrap();
    assert!(
        paused_text(&later, &cfg, &l).starts_with("Notifications paused until "),
        "{}",
        paused_text(&later, &cfg, &l)
    );
}

const PAUSE: [&str; 5] = [
    "notify-pause-0",
    "notify-pause-1",
    "notify-pause-2",
    "notify-pause-3",
    "notify-pause-4",
];
const LEVEL: [&str; 3] = ["notify-level-0", "notify-level-1", "notify-level-2"];

// The menu view over a fake session.

#[derive(Default)]
struct Calls {
    pauses: Vec<u32>,
    resumes: usize,
    prefs: Vec<(ConversationId, ConversationPrefs)>,
    extras: Vec<(ConversationId, domain::NotifyExtras)>,
}

struct Src {
    can_pause: bool,
    paused_until: Option<i64>,
    prefs: ConversationPrefs,
    extras: domain::NotifyExtras,
    calls: Rc<RefCell<Calls>>,
}

impl NotifyControls for Src {
    fn can_pause(&self) -> bool {
        self.can_pause
    }
    fn paused(&self, now: i64, tz: &TimeZone) -> Option<domain::DndEnds> {
        let s = DndStatus {
            snooze_until: self.paused_until,
            ..Default::default()
        };
        dnd_ends(&s, now, tz)
    }
    fn pause(&mut self, minutes: u32, _: &mut gpui::App) {
        self.calls.borrow_mut().pauses.push(minutes);
    }
    fn resume(&mut self, _: &mut gpui::App) {
        self.calls.borrow_mut().resumes += 1;
    }
    fn conversation_prefs(&self, _: &ConversationId) -> ConversationPrefs {
        self.prefs
    }
    fn set_conversation_prefs(
        &mut self,
        c: ConversationId,
        p: ConversationPrefs,
        _: &mut gpui::App,
    ) {
        self.calls.borrow_mut().prefs.push((c, p));
    }
    fn notify_extras(&self, _: &ConversationId) -> domain::NotifyExtras {
        self.extras
    }
    fn set_notify_extras(&mut self, c: ConversationId, e: domain::NotifyExtras, _: &mut gpui::App) {
        self.calls.borrow_mut().extras.push((c, e));
    }
    fn notify_config(&self, _: &gpui::App) -> SendLaterConfig {
        SendLaterConfig {
            presets: vec![],
            zone: madrid(),
            clock: Clock::H24,
            server: false,
        }
    }
}

type Menu = Entity<NotifyMenu<Src>>;

fn setup(
    cx: &mut TestAppContext,
    src: Src,
    kind: MenuKind,
    extra: Vec<MenuExtra>,
) -> (Menu, &mut VisualTestContext) {
    cx.update(|cx| {
        themes::init_default(cx);
        components::init(cx);
        components::set_now(cx, Arc::new(FixedNow(Timestamp::from_second(NOW).unwrap())));
    });
    let src = cx.new(|_| src);
    let (menu, vcx) = cx.add_window_view(move |w, cx| NotifyMenu::new(src, kind, extra, w, cx));
    (menu, vcx)
}

fn src(calls: &Rc<RefCell<Calls>>) -> Src {
    Src {
        can_pause: true,
        paused_until: None,
        prefs: ConversationPrefs::default(),
        extras: domain::NotifyExtras::default(),
        calls: calls.clone(),
    }
}

#[gpui::test]
fn pause_menu_snoozes_for_choice(cx: &mut TestAppContext) {
    for (ix, want) in [(0, 30), (1, 60), (2, 120), (3, 22 * 60)] {
        let calls = Rc::<RefCell<Calls>>::default();
        let (m, vcx) = setup(cx, src(&calls), MenuKind::Workspace, vec![]);
        m.update_in(vcx, |m, w, cx| m.choose_pause(ix, w, cx));
        assert_eq!(calls.borrow().pauses, [want], "row {ix}");
    }
}

#[gpui::test]
fn pause_menu_rows_paint_and_click(cx: &mut TestAppContext) {
    let calls = Rc::<RefCell<Calls>>::default();
    let (_m, vcx) = setup(cx, src(&calls), MenuKind::Workspace, vec![]);
    for sel in PAUSE {
        assert!(vcx.debug_bounds(sel).is_some(), "{sel}");
    }
    assert!(vcx.debug_bounds("notify-resume").is_none());
    let b = vcx.debug_bounds("notify-pause-1").unwrap();
    vcx.simulate_click(b.center(), gpui::Modifiers::none());
    assert_eq!(calls.borrow().pauses, [60]);
}

#[gpui::test]
fn custom_row_opens_a_field_and_pauses_for_a_valid_duration(cx: &mut TestAppContext) {
    let calls = Rc::<RefCell<Calls>>::default();
    let (m, vcx) = setup(cx, src(&calls), MenuKind::Workspace, vec![]);
    m.update_in(vcx, |m, w, cx| m.choose_pause(4, w, cx));
    assert!(calls.borrow().pauses.is_empty(), "opening is not a pause");
    assert!(vcx.debug_bounds("notify-custom-field").is_some());
    m.update(vcx, |m, cx| m.set_custom("bogus", cx));
    m.update(vcx, |m, cx| m.submit_custom(cx));
    assert!(calls.borrow().pauses.is_empty(), "invalid does not pause");
    m.update(vcx, |m, cx| m.set_custom("1h30m", cx));
    m.update(vcx, |m, cx| m.submit_custom(cx));
    assert_eq!(calls.borrow().pauses, [90]);
}

#[gpui::test]
fn resume_ends_snooze(cx: &mut TestAppContext) {
    let calls = Rc::<RefCell<Calls>>::default();
    let mut s = src(&calls);
    s.paused_until = Some(NOW + 1800);
    let (m, vcx) = setup(cx, s, MenuKind::Workspace, vec![]);
    // Paused: the pause choices give way to the paused line and Resume.
    assert!(vcx.debug_bounds("notify-pause-0").is_none());
    assert!(vcx.debug_bounds("notify-resume").is_some());
    assert!(m.read_with(vcx, |m, cx| m.paused(cx)).is_some());
    m.update(vcx, |m, cx| m.resume(cx));
    assert_eq!(calls.borrow().resumes, 1);
}

#[gpui::test]
fn controls_hidden_without_capability(cx: &mut TestAppContext) {
    let calls = Rc::<RefCell<Calls>>::default();
    let mut s = src(&calls);
    s.can_pause = false;
    let (_m, vcx) = setup(cx, s, MenuKind::Workspace, vec![]);
    for sel in PAUSE {
        assert!(vcx.debug_bounds(sel).is_none(), "{sel}");
    }
    assert!(vcx.debug_bounds("notify-resume").is_none());
}

#[gpui::test]
fn workspace_menu_lists_the_hosts_extra_entries(cx: &mut TestAppContext) {
    let calls = Rc::<RefCell<Calls>>::default();
    let ran = Rc::new(RefCell::new(0));
    let r = ran.clone();
    let extra = vec![MenuExtra {
        danger: false,
        divider_before: false,
        submenu: Vec::new(),
        icon: None,
        after: false,
        shortcut: None,
        label: "Remove workspace".into(),
        action: Rc::new(move |_, _| *r.borrow_mut() += 1),
    }];
    let mut s = src(&calls);
    s.can_pause = false;
    let (_m, vcx) = setup(cx, s, MenuKind::Workspace, extra);
    let b = vcx.debug_bounds("notify-extra-0").expect("extra entry");
    vcx.simulate_click(b.center(), gpui::Modifiers::none());
    assert_eq!(*ran.borrow(), 1);
}

#[gpui::test]
fn an_extra_shortcut_is_drawn_as_a_key_cap(cx: &mut TestAppContext) {
    let calls = Rc::<RefCell<Calls>>::default();
    let mut e = MenuExtra::new("Open in new window", Rc::new(|_, _| {}));
    e.icon = Some(components::IconName::External);
    e.after = true;
    e.shortcut = Some(components::display_binding("cmd-shift-o", true).into());
    let mut s = src(&calls);
    s.can_pause = false;
    let (_m, vcx) = setup(cx, s, MenuKind::Row(cid("C1")), vec![e]);
    assert!(vcx.debug_bounds("notify-extra-shortcut-0").is_some());
}

#[gpui::test]
fn level_menu_sets_prefs(cx: &mut TestAppContext) {
    let calls = Rc::<RefCell<Calls>>::default();
    let mut s = src(&calls);
    s.prefs = ConversationPrefs {
        level: NotifyLevel::All,
        muted: true,
    };
    let (m, vcx) = setup(cx, s, MenuKind::Conversation(cid("C1")), vec![]);
    // Choosing a level keeps the mute flag.
    m.update(vcx, |m, cx| m.choose_level(NotifyLevel::Nothing, cx));
    // Muting flips the flag and keeps the level.
    m.update(vcx, |m, cx| m.toggle_mute(cx));
    assert_eq!(
        calls.borrow().prefs,
        [
            (
                cid("C1"),
                ConversationPrefs {
                    level: NotifyLevel::Nothing,
                    muted: true
                }
            ),
            (
                cid("C1"),
                ConversationPrefs {
                    level: NotifyLevel::All,
                    muted: false
                }
            ),
        ]
    );
    for sel in LEVEL {
        assert!(vcx.debug_bounds(sel).is_some(), "{sel}");
    }
    // Three radios, no separate "Default" entry.
    assert!(vcx.debug_bounds("notify-level-3").is_none());
    assert!(vcx.debug_bounds("notify-mute").is_some());
    assert!(vcx.debug_bounds("notify-pause-0").is_none());
}

// The sidebar row menu: host entries around Notifications and Mute.

fn row_extras(ran: &Rc<RefCell<Vec<&'static str>>>) -> Vec<MenuExtra> {
    let entry = |name: &'static str| -> MenuExtra {
        let r = ran.clone();
        MenuExtra::new(name, Rc::new(move |_, _| r.borrow_mut().push(name)))
    };
    vec![
        entry("details").icon(components::IconName::Info),
        entry("star").icon(components::IconName::Star),
        entry("read")
            .icon(components::IconName::Check)
            .after_notifications(),
        entry("popout")
            .icon(components::IconName::External)
            .after_notifications(),
    ]
}

#[gpui::test]
fn row_menu_orders_entries_around_the_notification_rows(cx: &mut TestAppContext) {
    let calls = Rc::<RefCell<Calls>>::default();
    let ran = Rc::default();
    let (_m, vcx) = setup(cx, src(&calls), MenuKind::Row(cid("C1")), row_extras(&ran));
    let mut y = |sel: &'static str| {
        vcx.debug_bounds(sel)
            .unwrap_or_else(|| panic!("{sel}"))
            .origin
            .y
    };
    let order = [
        y("notify-extra-0"),
        y("notify-extra-1"),
        y("notify-levels"),
        y("notify-mute"),
        y("notify-extra-2"),
        y("notify-extra-3"),
    ];
    assert!(order.windows(2).all(|w| w[0] < w[1]), "{order:?}");
    // The levels are one step in; the pause controls never show.
    assert!(vcx.debug_bounds("notify-level-0").is_none());
    assert!(vcx.debug_bounds("notify-pause-0").is_none());
}

#[gpui::test]
fn row_menu_entries_run_their_actions(cx: &mut TestAppContext) {
    for (sel, want) in [
        ("notify-extra-0", "details"),
        ("notify-extra-1", "star"),
        ("notify-extra-2", "read"),
        ("notify-extra-3", "popout"),
    ] {
        let calls = Rc::<RefCell<Calls>>::default();
        let ran = Rc::default();
        let (_m, vcx) = setup(cx, src(&calls), MenuKind::Row(cid("C1")), row_extras(&ran));
        let b = vcx.debug_bounds(sel).unwrap();
        vcx.simulate_click(b.center(), gpui::Modifiers::none());
        assert_eq!(*ran.borrow(), [want]);
    }
}

#[gpui::test]
fn row_menu_notifications_drill_into_levels_and_mute_toggles(cx: &mut TestAppContext) {
    let calls = Rc::<RefCell<Calls>>::default();
    let ran = Rc::default();
    let (m, vcx) = setup(cx, src(&calls), MenuKind::Row(cid("C1")), row_extras(&ran));
    let b = vcx.debug_bounds("notify-mute").unwrap();
    vcx.simulate_click(b.center(), gpui::Modifiers::none());
    assert_eq!(calls.borrow().prefs.len(), 1);
    assert!(calls.borrow().prefs[0].1.muted);
    let (m2, vcx) = setup(cx, src(&calls), MenuKind::Row(cid("C1")), row_extras(&ran));
    let _ = m;
    let b = vcx.debug_bounds("notify-levels").unwrap();
    vcx.simulate_click(b.center(), gpui::Modifiers::none());
    assert!(m2.read_with(vcx, |m, _| m.levels_open()));
    // The levels open in a second popover beside the menu, which stays.
    let menu = vcx.debug_bounds("notify-menu").expect("menu stays");
    let sub = vcx.debug_bounds("notify-submenu").expect("submenu shown");
    assert!(sub.origin.x >= menu.right(), "{sub:?} beside {menu:?}");
    assert!(vcx.debug_bounds("notify-mute").is_some());
    let b = vcx.debug_bounds("notify-level-2").expect("levels shown");
    vcx.simulate_click(b.center(), gpui::Modifiers::none());
    let got = calls.borrow().prefs.last().unwrap().1;
    assert_eq!(got.level, NotifyLevel::Nothing);
}

/// The arrows move through a row menu's entries in the order drawn (wrapping
/// round), Enter runs the one marked, and Enter on Notifications opens the
/// levels, where the arrows move through the levels.
#[gpui::test]
fn row_menu_arrows_move_and_enter_runs_the_entry(cx: &mut TestAppContext) {
    for (keys, want) in [
        ("down enter", Some("details")),
        ("down down enter", Some("star")),
        ("down down down down down enter", Some("read")),
        ("up enter", Some("popout")),
        ("up up up up up up up enter", Some("popout")),
        ("down down down down enter", None),
    ] {
        let calls = Rc::<RefCell<Calls>>::default();
        let ran = Rc::default();
        let (_m, vcx) = setup(cx, src(&calls), MenuKind::Row(cid("C1")), row_extras(&ran));
        vcx.simulate_keystrokes(keys);
        match want {
            Some(w) => assert_eq!(*ran.borrow(), [w], "{keys}"),
            // The fourth entry is Mute.
            None => {
                assert!(ran.borrow().is_empty(), "{keys}");
                assert!(calls.borrow().prefs[0].1.muted, "{keys}");
            }
        }
    }
    let calls = Rc::<RefCell<Calls>>::default();
    let ran = Rc::default();
    let (m, vcx) = setup(cx, src(&calls), MenuKind::Row(cid("C1")), row_extras(&ran));
    vcx.simulate_keystrokes("down down down enter");
    assert!(m.read_with(vcx, |m, _| m.levels_open()));
    vcx.simulate_keystrokes("down down down enter");
    assert_eq!(calls.borrow().prefs[0].1.level, NotifyLevel::Nothing);
}

/// A menu without the levels (a direct message's title menu) keeps Mute and
/// the arrows skip the missing row.
#[gpui::test]
fn row_menu_without_levels_keeps_mute(cx: &mut TestAppContext) {
    let calls = Rc::<RefCell<Calls>>::default();
    let ran = Rc::default();
    let (m, vcx) = setup(cx, src(&calls), MenuKind::Row(cid("C1")), row_extras(&ran));
    m.update(vcx, |m, cx| m.hide_levels(cx));
    vcx.update(|window, cx| window.draw(cx).clear(cx));
    assert!(vcx.debug_bounds("notify-levels").is_none());
    assert!(vcx.debug_bounds("notify-mute").is_some());
    vcx.simulate_keystrokes("down down down enter");
    assert!(ran.borrow().is_empty());
    assert!(calls.borrow().prefs[0].1.muted);
}

#[gpui::test]
fn escape_in_the_levels_goes_back_then_closes(cx: &mut TestAppContext) {
    let calls = Rc::<RefCell<Calls>>::default();
    let ran = Rc::default();
    let (m, vcx) = setup(cx, src(&calls), MenuKind::Row(cid("C1")), row_extras(&ran));
    let dismissed = Rc::new(RefCell::new(0));
    let d = dismissed.clone();
    let _sub = vcx
        .update(|_, cx| cx.subscribe(&m, move |_, _: &gpui::DismissEvent, _| *d.borrow_mut() += 1));
    let b = vcx.debug_bounds("notify-levels").unwrap();
    vcx.simulate_click(b.center(), gpui::Modifiers::none());
    assert!(m.read_with(vcx, |m, _| m.levels_open()));
    vcx.dispatch_action(components::PickerDismiss);
    assert!(!m.read_with(vcx, |m, _| m.levels_open()));
    assert_eq!(*dismissed.borrow(), 0, "first Esc only steps back");
    vcx.dispatch_action(components::PickerDismiss);
    assert_eq!(*dismissed.borrow(), 1, "second Esc closes");
}

#[test]
fn bindings_show_as_glyphs_on_mac_and_words_elsewhere() {
    assert_eq!(
        components::display_binding("cmd-shift-o", true),
        "\u{2318}\u{21E7}O"
    );
    assert_eq!(
        components::display_binding("ctrl-shift-o", false),
        "Ctrl+Shift+O"
    );
    assert_eq!(components::display_binding("escape", true), "escape");
}

// Marks on the sidebar rows.

#[test]
fn sidebar_rows_show_level_and_mute_from_the_prefs() {
    use components::{SidebarRow, build_rows};
    let mut st = WorkspaceState::new(WorkspaceKey::new("fake", "w1"), 100);
    for id in ["c1", "c2", "c3"] {
        let mut c = conv(id, id);
        c.unread = true;
        st.conversations.insert(c.id.clone(), c);
    }
    st.local_notify_prefs.insert(
        cid("c1"),
        ConversationPrefs {
            level: NotifyLevel::Mentions,
            muted: false,
        },
    );
    st.local_notify_prefs.insert(
        cid("c2"),
        ConversationPrefs {
            level: NotifyLevel::Default,
            muted: true,
        },
    );
    let rows = build_rows(
        &st,
        None,
        &settings::SidebarSettings::default(),
        &Default::default(),
        &common::en(),
    );
    let find = |name: &str| {
        rows.iter()
            .find_map(|r| match r {
                SidebarRow::Conversation {
                    id, level, muted, ..
                } if id.0.as_ref() == name => Some((*level, *muted)),
                _ => None,
            })
            .expect(name)
    };
    assert_eq!(find("c1"), (NotifyLevel::Mentions, false));
    assert_eq!(find("c2"), (NotifyLevel::Default, true));
    assert_eq!(find("c3"), (NotifyLevel::Default, false));
    // The server's prefs count instead once the provider keeps them.
    st.caps.notify_prefs = true;
    let rows = build_rows(
        &st,
        None,
        &settings::SidebarSettings::default(),
        &Default::default(),
        &common::en(),
    );
    assert!(rows.iter().all(|r| !matches!(
        r,
        SidebarRow::Conversation { level, .. } if *level != NotifyLevel::Default
    )));
}

#[test]
fn level_marks() {
    use components::level_mark;
    assert_eq!(level_mark(NotifyLevel::Default), None);
    assert!(level_mark(NotifyLevel::All).is_some());
    assert_eq!(level_mark(NotifyLevel::Mentions), Some("@"));
    assert!(level_mark(NotifyLevel::Nothing).is_some());
}

// The rail's paused mark.

#[test]
fn rail_marks_a_paused_workspace() {
    use components::rail::{RailItem, rail_items};
    let key = WorkspaceKey::new("fake", "w1");
    let account = domain::AccountInfo {
        key: key.clone(),
        name: Arc::from("One"),
        org: None,
        icon: None,
    };
    let me = domain::test_support::uid("u1");
    let mut st = WorkspaceState::new(key.clone(), 100);
    st.self_user = Some(me.clone());
    st.dnd.insert(
        me,
        DndStatus {
            snooze_until: Some(NOW + 60),
            ..Default::default()
        },
    );
    let paused = |now| {
        let items = rail_items(
            std::slice::from_ref(&account),
            &[(key.clone(), &st)],
            None,
            &|_| None,
            now,
        );
        match &items[0] {
            RailItem::Workspace(w) => w.paused,
            RailItem::Org { .. } => unreachable!(),
        }
    };
    assert!(paused(NOW));
    assert!(!paused(NOW + 60), "the mark ends with the pause");
}

#[gpui::test]
fn conversation_menu_lists_the_board_extras(cx: &mut TestAppContext) {
    let calls = Rc::<RefCell<Calls>>::default();
    let (_m, vcx) = setup(cx, src(&calls), MenuKind::Conversation(cid("C1")), vec![]);
    for sel in [
        "notify-threads",
        "notify-sound",
        "notify-mute-hour",
        "notify-mute",
    ] {
        assert!(vcx.debug_bounds(sel).is_some(), "{sel}");
    }
}

#[gpui::test]
fn thread_replies_and_sound_rows_flip_the_extras(cx: &mut TestAppContext) {
    let calls = Rc::<RefCell<Calls>>::default();
    let (_m, vcx) = setup(cx, src(&calls), MenuKind::Conversation(cid("C1")), vec![]);
    // Sound opens its choices; "Off" (the second) turns the sound off.
    for sel in ["notify-threads", "notify-sound", "notify-sound-1"] {
        vcx.run_until_parked();
        let b = vcx.debug_bounds(sel).expect(sel);
        vcx.simulate_click(b.center(), gpui::Modifiers::none());
    }
    assert_eq!(
        calls.borrow().extras,
        [
            (
                cid("C1"),
                domain::NotifyExtras {
                    threads_off: true,
                    ..Default::default()
                }
            ),
            (
                cid("C1"),
                domain::NotifyExtras {
                    sound_off: true,
                    ..Default::default()
                }
            ),
        ]
    );
}

/// The level follows the setting while it is `Default`: the radio of the
/// settings level is chosen and tagged, and choosing it again stores
/// `Default`, not the level itself.
#[gpui::test]
fn level_radios_tag_the_default_and_keep_following_it(cx: &mut TestAppContext) {
    let calls = Rc::<RefCell<Calls>>::default();
    let (m, vcx) = setup(cx, src(&calls), MenuKind::Conversation(cid("C1")), vec![]);
    // No settings store: the default is Mentions (the second radio).
    let d = vcx.update(|_, cx| components::notify_default_level(cx));
    assert_eq!(d, NotifyLevel::Mentions);
    m.update(vcx, |m, cx| m.choose_level(NotifyLevel::Mentions, cx));
    m.update(vcx, |m, cx| m.choose_level(NotifyLevel::All, cx));
    let levels: Vec<_> = calls.borrow().prefs.iter().map(|(_, p)| p.level).collect();
    assert_eq!(levels, [NotifyLevel::Default, NotifyLevel::All]);
}

#[gpui::test]
fn mute_for_one_hour_stores_a_deadline(cx: &mut TestAppContext) {
    let calls = Rc::<RefCell<Calls>>::default();
    let mut s = src(&calls);
    s.extras.sound_off = true;
    let (_m, vcx) = setup(cx, s, MenuKind::Conversation(cid("C1")), vec![]);
    let b = vcx.debug_bounds("notify-mute-hour").expect("row");
    vcx.simulate_click(b.center(), gpui::Modifiers::none());
    assert_eq!(
        calls.borrow().extras,
        [(
            cid("C1"),
            domain::NotifyExtras {
                sound_off: true,
                mute_until: Some(NOW + 3600),
                ..Default::default()
            }
        )]
    );
    // The flag is untouched: the deadline alone mutes.
    assert!(calls.borrow().prefs.is_empty());
}

#[gpui::test]
fn timed_mute_offers_unmute_and_clears_the_deadline(cx: &mut TestAppContext) {
    let calls = Rc::<RefCell<Calls>>::default();
    let mut s = src(&calls);
    s.extras.mute_until = Some(NOW + 600);
    let (m, vcx) = setup(cx, s, MenuKind::Conversation(cid("C1")), vec![]);
    // Muted by the deadline: no second "Mute for 1 hour" row.
    assert!(vcx.debug_bounds("notify-mute-hour").is_none());
    m.update(vcx, |m, cx| m.toggle_mute(cx));
    assert_eq!(
        calls.borrow().extras,
        [(cid("C1"), domain::NotifyExtras::default())]
    );
    // The flag was never set: it is not written.
    assert!(calls.borrow().prefs.is_empty());
}

#[gpui::test]
fn an_expired_deadline_does_not_count_as_muted(cx: &mut TestAppContext) {
    let calls = Rc::<RefCell<Calls>>::default();
    let mut s = src(&calls);
    s.extras.mute_until = Some(NOW - 1);
    let (m, vcx) = setup(cx, s, MenuKind::Conversation(cid("C1")), vec![]);
    assert!(!m.read_with(vcx, |m, cx| m.muted_now(cx)));
    assert!(vcx.debug_bounds("notify-mute-hour").is_some());
}

/// The Sound choices open as a submenu beside the menu, aligned to the
/// Sound row, and the menu does not grow.
#[gpui::test]
fn sound_choices_open_beside_the_menu(cx: &mut TestAppContext) {
    let calls = Rc::<RefCell<Calls>>::default();
    let (_m, vcx) = setup(cx, src(&calls), MenuKind::Conversation(cid("C1")), vec![]);
    let before = vcx.debug_bounds("notify-menu").expect("menu");
    assert!(vcx.debug_bounds("notify-sound-menu").is_none());
    let row = vcx.debug_bounds("notify-sound").expect("row");
    vcx.simulate_click(row.center(), gpui::Modifiers::none());
    vcx.run_until_parked();
    let menu = vcx.debug_bounds("notify-menu").expect("menu");
    let sub = vcx.debug_bounds("notify-sound-menu").expect("submenu");
    assert_eq!(menu.size.height, before.size.height, "the menu grew");
    assert!(
        sub.left() >= menu.right() || sub.right() <= menu.left(),
        "{sub:?} overlaps {menu:?}"
    );
    assert!(
        (sub.top() - row.top()).abs() <= gpui::px(1.0),
        "top aligned with the Sound row: {sub:?} {row:?}"
    );
    // A second click on the row closes it again.
    vcx.simulate_click(row.center(), gpui::Modifiers::none());
    vcx.run_until_parked();
    assert!(vcx.debug_bounds("notify-sound-menu").is_none());
}

/// The menu pushed against the window's right edge.
struct RightEdge(Menu);

impl gpui::Render for RightEdge {
    fn render(
        &mut self,
        _: &mut gpui::Window,
        _: &mut gpui::Context<Self>,
    ) -> impl gpui::IntoElement {
        use gpui::{ParentElement as _, Styled as _};
        gpui::div()
            .size_full()
            .flex()
            .justify_end()
            .child(self.0.clone())
    }
}

/// With no room to the right the submenu flips to the left of the menu.
#[gpui::test]
fn sound_submenu_flips_left_without_room(cx: &mut TestAppContext) {
    let calls = Rc::<RefCell<Calls>>::default();
    cx.update(|cx| {
        themes::init_default(cx);
        components::init(cx);
        components::set_now(cx, Arc::new(FixedNow(Timestamp::from_second(NOW).unwrap())));
    });
    let src = cx.new(|_| src(&calls));
    let (_host, vcx) = cx.add_window_view(move |w, cx| {
        let m = cx.new(|cx| NotifyMenu::new(src, MenuKind::Conversation(cid("C1")), vec![], w, cx));
        RightEdge(m)
    });
    vcx.run_until_parked();
    let row = vcx.debug_bounds("notify-sound").expect("row");
    vcx.simulate_click(row.center(), gpui::Modifiers::none());
    vcx.run_until_parked();
    let menu = vcx.debug_bounds("notify-menu").expect("menu");
    let sub = vcx.debug_bounds("notify-sound-menu").expect("submenu");
    assert!(
        sub.right() <= menu.left(),
        "{sub:?} not left of {menu:?} row {row:?}"
    );
}

/// The row menu's levels open as a submenu beside the Notifications row,
/// top aligned with it, and the menu keeps its size.
#[gpui::test]
fn levels_open_as_a_submenu_beside_the_notifications_row(cx: &mut TestAppContext) {
    let calls = Rc::<RefCell<Calls>>::default();
    let ran = Rc::default();
    let (_m, vcx) = setup(cx, src(&calls), MenuKind::Row(cid("C1")), row_extras(&ran));
    let before = vcx.debug_bounds("notify-menu").expect("menu");
    assert!(vcx.debug_bounds("notify-submenu").is_none());
    let row = vcx.debug_bounds("notify-levels").expect("row");
    vcx.simulate_click(row.center(), gpui::Modifiers::none());
    vcx.run_until_parked();
    let menu = vcx.debug_bounds("notify-menu").expect("menu");
    let sub = vcx.debug_bounds("notify-submenu").expect("submenu");
    assert_eq!(menu.size, before.size, "the menu changed size");
    assert_eq!(menu.origin, before.origin, "the menu moved");
    assert!(sub.left() >= menu.right(), "{sub:?} not right of {menu:?}");
    assert!(
        (sub.top() - row.top()).abs() <= gpui::px(1.0),
        "top aligned with the Notifications row: {sub:?} {row:?}"
    );
}

/// With no room to the right the levels flip to the left of the menu.
#[gpui::test]
fn levels_submenu_flips_left_without_room(cx: &mut TestAppContext) {
    let calls = Rc::<RefCell<Calls>>::default();
    let ran = Rc::default();
    cx.update(|cx| {
        themes::init_default(cx);
        components::init(cx);
        components::set_now(cx, Arc::new(FixedNow(Timestamp::from_second(NOW).unwrap())));
    });
    let src = cx.new(|_| src(&calls));
    let (_host, vcx) = cx.add_window_view(move |w, cx| {
        let m =
            cx.new(|cx| NotifyMenu::new(src, MenuKind::Row(cid("C1")), row_extras(&ran), w, cx));
        RightEdge(m)
    });
    vcx.run_until_parked();
    let row = vcx.debug_bounds("notify-levels").expect("row");
    vcx.simulate_click(row.center(), gpui::Modifiers::none());
    vcx.run_until_parked();
    let menu = vcx.debug_bounds("notify-menu").expect("menu");
    let sub = vcx.debug_bounds("notify-submenu").expect("submenu");
    assert!(sub.right() <= menu.left(), "{sub:?} not left of {menu:?}");
}

/// Arrows reach the Sound row, Right opens the submenu, Down moves, Enter
/// picks; Left and Escape close only the submenu.
#[gpui::test]
fn sound_submenu_keyboard(cx: &mut TestAppContext) {
    let calls = Rc::<RefCell<Calls>>::default();
    let (m, vcx) = setup(cx, src(&calls), MenuKind::Conversation(cid("C1")), vec![]);
    // Three level radios, thread replies, then Sound.
    vcx.simulate_keystrokes("down down down down down right");
    vcx.run_until_parked();
    assert!(m.read_with(vcx, |m, _| m.sound_choices_open()));
    assert!(vcx.debug_bounds("notify-sound-menu").is_some());
    // Left closes the submenu; the menu stays.
    vcx.simulate_keystrokes("left");
    assert!(!m.read_with(vcx, |m, _| m.sound_choices_open()));
    // Enter opens it again; Escape closes only the submenu.
    vcx.simulate_keystrokes("enter");
    assert!(m.read_with(vcx, |m, _| m.sound_choices_open()));
    let dismissed = Rc::new(std::cell::Cell::new(false));
    let d = dismissed.clone();
    let _s = vcx.update(|_, cx| cx.subscribe(&m, move |_, _: &gpui::DismissEvent, _| d.set(true)));
    vcx.simulate_keystrokes("escape");
    assert!(!m.read_with(vcx, |m, _| m.sound_choices_open()));
    assert!(!dismissed.get(), "the first Escape keeps the menu");
    // Open, move to Off, pick it.
    vcx.simulate_keystrokes("right down enter");
    vcx.run_until_parked();
    assert!(!m.read_with(vcx, |m, _| m.sound_choices_open()));
    assert_eq!(
        calls.borrow().extras,
        [(
            cid("C1"),
            domain::NotifyExtras {
                sound_off: true,
                ..Default::default()
            }
        )]
    );
    // The mark is back on the Sound row: Escape now dismisses the menu.
    vcx.simulate_keystrokes("escape");
    assert!(dismissed.get());
}

#[gpui::test]
fn the_notification_menu_items_are_named(cx: &mut TestAppContext) {
    let calls = Rc::<RefCell<Calls>>::default();
    let (_m, vcx) = setup(cx, src(&calls), MenuKind::Workspace, vec![]);
    let names = common::menu_item_names(vcx);
    assert!(names.len() > 1, "{names:?}");
}

#[gpui::test]
fn the_conversation_menu_items_are_named(cx: &mut TestAppContext) {
    let calls = Rc::<RefCell<Calls>>::default();
    let kind = MenuKind::Conversation(cid("C1"));
    let (_m, vcx) = setup(cx, src(&calls), kind, vec![]);
    let names = common::menu_item_names(vcx);
    assert!(names.len() > 1, "{names:?}");
}

/// A submenu fades and slides beside its row, stays drawn while it leaves
/// and then is gone (PAR-188).
#[gpui::test]
fn a_submenu_slides_in_and_fades_out(cx: &mut TestAppContext) {
    let calls = Rc::default();
    let (menu, vcx) = setup(cx, src(&calls), MenuKind::Conversation(cid("C1")), vec![]);
    vcx.run_until_parked();
    menu.update(vcx, |m, cx| m.toggle_sound_choices(cx));
    vcx.run_until_parked();
    let x = |vcx: &mut VisualTestContext| {
        vcx.debug_bounds("notify-sound-menu")
            .expect("submenu")
            .origin
            .x
    };
    let first = x(vcx);
    crate::common::settle(vcx);
    assert_eq!(x(vcx) - first, themes::metrics::SPACE_2);
    crate::common::assert_no_frames(vcx);
    menu.update(vcx, |m, cx| m.toggle_sound_choices(cx));
    vcx.run_until_parked();
    assert!(vcx.debug_bounds("notify-sound-menu").is_some(), "leaving");
    crate::common::settle(vcx);
    assert!(vcx.debug_bounds("notify-sound-menu").is_none());
    crate::common::assert_no_frames(vcx);
}

#[gpui::test]
fn a_submenu_is_at_once_under_reduce_motion(cx: &mut TestAppContext) {
    cx.update(|cx| cx.set_reduce_motion(true));
    let calls = Rc::default();
    let (menu, vcx) = setup(cx, src(&calls), MenuKind::Conversation(cid("C1")), vec![]);
    menu.update(vcx, |m, cx| m.toggle_sound_choices(cx));
    vcx.run_until_parked();
    assert!(vcx.debug_bounds("notify-sound-menu").is_some());
    crate::common::assert_no_frames(vcx);
    menu.update(vcx, |m, cx| m.toggle_sound_choices(cx));
    vcx.run_until_parked();
    assert!(vcx.debug_bounds("notify-sound-menu").is_none());
    crate::common::assert_no_frames(vcx);
}

/// "Move to" is one row that opens its sections in a submenu (D2-S1).
#[gpui::test]
fn an_extra_with_a_submenu_opens_its_entries(cx: &mut TestAppContext) {
    let calls = Rc::<RefCell<Calls>>::default();
    let ran = Rc::new(RefCell::new(Vec::new()));
    let child = |name: &'static str| {
        let r = ran.clone();
        MenuExtra::new(name, Rc::new(move |_, _| r.borrow_mut().push(name)))
    };
    let parent = MenuExtra::new("Move to", Rc::new(|_, _| {}))
        .with_submenu(vec![child("Focus"), child("Projects")]);
    let mut s = src(&calls);
    s.can_pause = false;
    let (m, vcx) = setup(cx, s, MenuKind::Row(cid("C1")), vec![parent]);
    assert!(vcx.debug_bounds("notify-sub-extra-0").is_none());
    let b = vcx.debug_bounds("notify-extra-0").expect("parent row");
    vcx.simulate_click(b.center(), gpui::Modifiers::none());
    assert_eq!(
        m.read_with(vcx, |m, _| m.submenu_labels(0)),
        ["Focus", "Projects"]
    );
    crate::common::settle(vcx);
    let c = vcx.debug_bounds("notify-sub-extra-1").expect("child");
    assert!(c.left() >= b.right(), "beside the menu: {c:?} {b:?}");
    vcx.simulate_click(c.center(), gpui::Modifiers::none());
    assert_eq!(*ran.borrow(), ["Projects"]);
}

#[gpui::test]
fn the_submenu_is_reachable_from_the_keyboard(cx: &mut TestAppContext) {
    // `left` must take the submenu away at once, not fade it out.
    cx.update(|cx| cx.set_reduce_motion(true));
    let calls = Rc::<RefCell<Calls>>::default();
    let ran = Rc::new(RefCell::new(0));
    let r = ran.clone();
    let parent = MenuExtra::new("Move to", Rc::new(|_, _| {})).with_submenu(vec![MenuExtra::new(
        "Focus",
        Rc::new(move |_, _| *r.borrow_mut() += 1),
    )]);
    let mut s = src(&calls);
    s.can_pause = false;
    let (_m, vcx) = setup(cx, s, MenuKind::Row(cid("C1")), vec![parent]);
    // Down to the row, right into the submenu, back out, in again, Enter.
    vcx.simulate_keystrokes("down right");
    assert!(vcx.debug_bounds("notify-sub-extra-0").is_some());
    vcx.simulate_keystrokes("left");
    assert!(vcx.debug_bounds("notify-sub-extra-0").is_none());
    vcx.simulate_keystrokes("enter enter");
    assert_eq!(*ran.borrow(), 1);
}

/// The header menu's Mute row has an icon like its neighbours (D2-21).
#[gpui::test]
fn the_conversation_mute_row_has_an_icon(cx: &mut TestAppContext) {
    let calls = Rc::<RefCell<Calls>>::default();
    let (_m, vcx) = setup(cx, src(&calls), MenuKind::Conversation(cid("C1")), vec![]);
    assert!(vcx.debug_bounds("notify-mute-icon").is_some());
}

/// A menu grows for a long label instead of cutting it (D2-21).
#[gpui::test]
fn a_menu_grows_for_a_long_label(cx: &mut TestAppContext) {
    let calls = Rc::<RefCell<Calls>>::default();
    let mut s = src(&calls);
    s.can_pause = false;
    let long = MenuExtra::new(
        "Abrir esta conversación en una ventana nueva",
        Rc::new(|_, _| {}),
    );
    let (_m, vcx) = setup(cx, s, MenuKind::Row(cid("C1")), vec![long]);
    let menu = vcx.debug_bounds("notify-menu").expect("menu");
    assert!(
        menu.size.width > themes::metrics::LAYOUT_POPOVER_SM,
        "{menu:?}"
    );
    assert!(
        menu.size.width <= themes::metrics::LAYOUT_POPOVER_LG,
        "{menu:?}"
    );
}
