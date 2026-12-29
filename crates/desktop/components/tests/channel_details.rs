//! The channel details panel: tabs, the members list and its filter, Esc and
//! the close button, and the header buttons that open it.
use crate::common;

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use components::{
    ChannelDetailsEvent, ChannelDetailsPanel, ChannelDetailsSource, DetailsTab, NotifyControls,
    filter_members, member_rows,
};
use domain::test_support::msg;
use domain::test_support::{cid, conv, member, uid};
use domain::{ConversationId, ConversationKind, HistoryPage, Input, WorkspaceState, reduce};
use gpui::{AppContext as _, Entity, TestAppContext, VisualTestContext};
use settings::WorkspaceKey;

struct Src {
    state: WorkspaceState,
    open: Option<ConversationId>,
    admin: bool,
    /// The provider can list a channel's members.
    list: bool,
    /// Times the panel asked for the member list.
    loads: usize,
    /// The provider has a web link for conversations.
    link: bool,
}

impl NotifyControls for Src {}

impl ChannelDetailsSource for Src {
    fn details_state(&self) -> &WorkspaceState {
        &self.state
    }
    fn details_conversation(&self) -> Option<&ConversationId> {
        self.open.as_ref()
    }
    fn details_can_admin(&self) -> bool {
        self.admin
    }
    fn details_can_list_members(&self) -> bool {
        self.list
    }
    fn details_link(&self) -> Option<String> {
        let open = self.open.as_ref().filter(|_| self.link)?;
        Some(format!("https://example.invalid/{}", open.0))
    }
    fn details_load_members(&mut self, _cx: &mut gpui::App) {
        self.loads += 1;
    }
}

fn en() -> i18n::Localizer {
    common::en()
}

/// A private group of five people the provider lists, Ana active.
fn src() -> Src {
    let mut state = WorkspaceState::new(WorkspaceKey::new("fake", "w1"), 10);
    let mut c = conv("G1", "team");
    c.kind = ConversationKind::Group;
    c.topic = Arc::from("Release planning");
    c.member_ids = Arc::from([uid("u1"), uid("u2"), uid("u3"), uid("u4"), uid("u5")]);
    state.conversations.insert(c.id.clone(), c);
    for (id, name) in [
        ("u1", "Me"),
        ("u2", "Ana Reyes"),
        ("u3", "Ben Okafor"),
        ("u4", "Carla Vidal"),
        ("u5", "Dan Weber"),
    ] {
        state.members.insert(uid(id), member(id, name));
    }
    state.self_user = Some(uid("u1"));
    state.presence.insert(uid("u2"), true);
    Src {
        state,
        open: Some(cid("G1")),
        admin: false,
        list: false,
        loads: 0,
        link: false,
    }
}

fn setup(
    cx: &mut TestAppContext,
) -> (
    Entity<Src>,
    Entity<ChannelDetailsPanel<Src>>,
    &mut VisualTestContext,
) {
    cx.update(|cx| {
        themes::init_default(cx);
        components::init(cx);
    });
    let s = cx.new(|_| src());
    let s2 = s.clone();
    let (panel, vcx) = cx.add_window_view(move |_, cx| ChannelDetailsPanel::new(s2, cx));
    (s, panel, vcx)
}

#[test]
fn members_list_puts_you_then_active_people_first() {
    let s = src();
    let list = member_rows(&s.state, &s.state.conversations[&cid("G1")], &en());
    assert!(!list.recent);
    let names: Vec<_> = list.rows.iter().map(|r| r.name.as_str()).collect();
    assert_eq!(
        names,
        [
            "Me (you)",
            "Ana Reyes",
            "Ben Okafor",
            "Carla Vidal",
            "Dan Weber"
        ]
    );
    assert_eq!(list.rows[1].active, Some(true));
    assert_eq!(list.rows[2].active, None);
}

#[test]
fn members_filter_matches_names_ignoring_case() {
    let s = src();
    let list = member_rows(&s.state, &s.state.conversations[&cid("G1")], &en());
    let hit = |q: &str| -> Vec<&str> {
        filter_members(&list.rows, q)
            .into_iter()
            .map(|r| r.name.as_str())
            .collect()
    };
    assert_eq!(hit("").len(), 5);
    assert_eq!(hit("  "), hit(""));
    assert_eq!(hit("ben"), ["Ben Okafor"]);
    assert_eq!(hit("VIDAL"), ["Carla Vidal"]);
    assert!(hit("zzz").is_empty());
}

/// You first, then active people, then by name ignoring case; equal names keep
/// the provider's order.
#[test]
fn members_order_is_you_then_active_then_name_ignoring_case() {
    let mut s = src();
    let ids = ["u1", "u2", "u3", "u4", "u5", "u6", "u7", "u8"];
    for (id, name) in [
        ("u1", "zoe"),
        ("u2", "carla Vidal"),
        ("u3", "Ben Okafor"),
        ("u4", "ana reyes"),
        ("u5", "Émile Roux"),
        ("u6", "DAN weber"),
        ("u7", "Ana Reyes"),
        ("u8", "bea Soler"),
    ] {
        s.state.members.insert(uid(id), member(id, name));
    }
    let c = s.state.conversations.get_mut(&cid("G1")).unwrap();
    c.member_ids = ids.iter().map(|i| uid(i)).collect();
    s.state.presence.clear();
    s.state.presence.insert(uid("u6"), true);
    s.state.presence.insert(uid("u8"), true);
    s.state.presence.insert(uid("u3"), false);
    let list = member_rows(&s.state, &s.state.conversations[&cid("G1")], &en());
    let got: Vec<_> = list.rows.iter().map(|r| r.id.clone()).collect();
    let want: Vec<_> = ["u1", "u8", "u6", "u4", "u7", "u3", "u2", "u5"]
        .iter()
        .map(|i| uid(i))
        .collect();
    assert_eq!(got, want);
}

#[test]
fn members_filter_matches_titles_and_mixed_case_queries() {
    let mut s = src();
    s.state
        .members
        .insert(uid("u5"), member("u5", "ÉMILE Roux"));
    s.state.profiles.insert(
        uid("u3"),
        domain::Profile {
            user: uid("u3"),
            display_name: "Ben Okafor".into(),
            own_display_name: Default::default(),
            real_name: "Ben Okafor".into(),
            title: Some("Staff ENGINEER".into()),
            pronouns: None,
            tz: None,
            status: None,
            email: None,
            phone: None,
            fields: Vec::new(),
            image: None,
            is_bot: false,
            deleted: false,
        },
    );
    let list = member_rows(&s.state, &s.state.conversations[&cid("G1")], &en());
    let hit = |q: &str| -> Vec<&str> {
        filter_members(&list.rows, q)
            .into_iter()
            .map(|r| r.name.as_str())
            .collect()
    };
    assert_eq!(hit("engineer"), ["Ben Okafor"]);
    assert_eq!(hit(" StAfF "), ["Ben Okafor"]);
    assert_eq!(hit("émile"), ["ÉMILE Roux"]);
    assert_eq!(hit("ME"), ["Me (you)"]);
}

#[gpui::test]
fn panel_filters_the_members_as_the_query_changes(cx: &mut TestAppContext) {
    let (_s, panel, vcx) = setup(cx);
    panel.update(vcx, |p, cx| {
        p.set_tab(DetailsTab::Members, cx);
        assert_eq!(p.visible_members(cx).len(), 5);
        p.set_query("an", cx);
    });
    let names: Vec<String> = panel.read_with(vcx, |p, cx| {
        p.visible_members(cx).into_iter().map(|r| r.name).collect()
    });
    assert_eq!(names, ["Ana Reyes", "Dan Weber"]);
    vcx.update(|window, cx| window.draw(cx).clear(cx));
    assert!(vcx.debug_bounds("details-members-search").is_some());
}

#[gpui::test]
fn tabs_switch_and_start_on_about(cx: &mut TestAppContext) {
    let (_s, panel, vcx) = setup(cx);
    panel.read_with(vcx, |p, _| assert_eq!(p.tab(), DetailsTab::About));
    vcx.update(|window, cx| window.draw(cx).clear(cx));
    let members = vcx.debug_bounds("details-tab-members").expect("tab");
    vcx.simulate_click(members.center(), gpui::Modifiers::none());
    panel.read_with(vcx, |p, _| assert_eq!(p.tab(), DetailsTab::Members));
}

#[gpui::test]
fn escape_and_the_close_button_close_the_panel(cx: &mut TestAppContext) {
    let (_s, panel, vcx) = setup(cx);
    let closed = Arc::new(AtomicUsize::new(0));
    let c = closed.clone();
    let sub = vcx.update(|_, cx| {
        cx.subscribe(&panel, move |_, _: &ChannelDetailsEvent, _| {
            c.fetch_add(1, Ordering::SeqCst);
        })
    });
    std::mem::forget(sub);
    vcx.update(|window, cx| {
        let focus = gpui::Focusable::focus_handle(panel.read(cx), cx);
        window.focus(&focus, cx);
    });
    vcx.simulate_keystrokes("escape");
    assert_eq!(closed.load(Ordering::SeqCst), 1);
    vcx.update(|window, cx| window.draw(cx).clear(cx));
    let x = vcx.debug_bounds("details-close").expect("close");
    vcx.simulate_click(x.center(), gpui::Modifiers::none());
    assert_eq!(closed.load(Ordering::SeqCst), 2);
}

#[gpui::test]
fn about_shows_the_topic_and_the_kind(cx: &mut TestAppContext) {
    let (_s, panel, vcx) = setup(cx);
    vcx.update(|window, cx| window.draw(cx).clear(cx));
    assert!(vcx.debug_bounds("details-about-topic").is_some());
    panel.read_with(vcx, |p, cx| {
        let a = p.about(cx).expect("about");
        assert_eq!(a.topic.as_deref(), Some("Release planning"));
        assert_eq!(a.members, Some(5));
    });
}

/// A channel the provider does not list members for, with `authors` writing in
/// it oldest first.
fn recent_src(authors: &[&str]) -> Src {
    let mut s = src();
    let mut c = conv("C9", "random");
    c.member_count = Some(900);
    s.state.conversations.insert(c.id.clone(), c);
    for a in authors {
        s.state
            .members
            .entry(uid(a))
            .or_insert_with(|| member(a, &format!("Person {a}")));
    }
    let messages = authors
        .iter()
        .enumerate()
        .map(|(i, a)| {
            let mut m = msg("C9", &format!("{}.000001", 1000 + i), "hello");
            m.author = Some(uid(a));
            m
        })
        .collect();
    reduce(
        &mut s.state,
        Input::HistoryLoaded {
            conversation: cid("C9"),
            page: HistoryPage {
                messages,
                has_more: false,
                thread_read: None,
            },
        },
    );
    s.open = Some(cid("C9"));
    s
}

#[test]
fn without_a_member_list_the_people_are_the_recent_authors() {
    let s = recent_src(&["u2", "u3", "u2", "u4"]);
    let c = &s.state.conversations[&cid("C9")];
    let list = member_rows(&s.state, c, &en());
    assert!(list.recent);
    let names: Vec<_> = list.rows.iter().map(|r| r.name.as_str()).collect();
    // Each author once, listed like members (active first, then by name).
    assert_eq!(names, ["Ana Reyes", "Ben Okafor", "Carla Vidal"]);
}

#[test]
fn header_people_stop_after_the_limit_and_say_when_they_are_recent() {
    let authors: Vec<String> = (10..40).map(|i| format!("u{i}")).collect();
    let refs: Vec<&str> = authors.iter().map(String::as_str).collect();
    let s = recent_src(&refs);
    let c = &s.state.conversations[&cid("C9")];
    let (people, recent) = components::recent_people(&s.state, c, 3);
    assert_eq!(people.len(), 3);
    assert!(recent);
    // Newest first.
    assert_eq!(people[0], uid("u39"));
    let (listed, recent) =
        components::recent_people(&s.state, &s.state.conversations[&cid("G1")], 3);
    assert!(!recent);
    assert_eq!(listed.len(), 3);
}

#[gpui::test]
fn the_recent_authors_tab_says_so(cx: &mut TestAppContext) {
    cx.update(|cx| {
        themes::init_default(cx);
        components::init(cx);
    });
    let s = cx.new(|_| recent_src(&["u2", "u3"]));
    let (panel, vcx) = cx.add_window_view(move |_, cx| ChannelDetailsPanel::new(s, cx));
    panel.update(vcx, |p, cx| p.set_tab(DetailsTab::Members, cx));
    vcx.update(|window, cx| window.draw(cx).clear(cx));
    assert!(vcx.debug_bounds("details-members-recent").is_some());
    assert!(vcx.debug_bounds("details-members-more").is_none());
}

#[gpui::test]
fn a_long_member_list_stops_at_the_cap_with_a_more_line(cx: &mut TestAppContext) {
    cx.update(|cx| {
        themes::init_default(cx);
        components::init(cx);
    });
    let mut base = src();
    let ids: Vec<_> = (0..260).map(|i| uid(&format!("m{i}"))).collect();
    for (i, id) in ids.iter().enumerate() {
        base.state
            .members
            .insert(id.clone(), member(&id.0, &format!("Member {i:03}")));
    }
    let mut c = base.state.conversations[&cid("G1")].clone();
    c.member_ids = ids.into();
    base.state.conversations.insert(c.id.clone(), c);
    let s = cx.new(|_| base);
    let (panel, vcx) = cx.add_window_view(move |_, cx| ChannelDetailsPanel::new(s, cx));
    panel.update(vcx, |p, cx| p.set_tab(DetailsTab::Members, cx));
    vcx.update(|window, cx| window.draw(cx).clear(cx));
    assert!(vcx.debug_bounds("details-members-more").is_some());
    panel.read_with(vcx, |p, cx| assert_eq!(p.visible_members(cx).len(), 260));
}

#[gpui::test]
fn a_different_conversation_starts_on_about_with_no_filter(cx: &mut TestAppContext) {
    let (s, panel, vcx) = setup(cx);
    panel.update(vcx, |p, cx| {
        p.set_tab(DetailsTab::Members, cx);
        p.set_query("ana", cx);
    });
    // Same conversation touched again: the tab and filter stay.
    s.update(vcx, |_, cx| cx.notify());
    panel.read_with(vcx, |p, cx| {
        assert_eq!(p.tab(), DetailsTab::Members);
        assert_eq!(p.visible_members(cx).len(), 1);
    });
    s.update(vcx, |src, cx| {
        let mut c = conv("G2", "other");
        c.kind = ConversationKind::Group;
        src.state.conversations.insert(c.id.clone(), c);
        src.open = Some(cid("G2"));
        cx.notify();
    });
    panel.read_with(vcx, |p, _| assert_eq!(p.tab(), DetailsTab::About));
    panel.update(vcx, |p, cx| {
        p.set_tab(DetailsTab::Members, cx);
    });
    panel.read_with(vcx, |p, cx| {
        // The filter was cleared: the (empty) list is not filtered to nothing.
        assert!(p.visible_members(cx).is_empty());
    });
}

#[gpui::test]
fn with_admin_about_shows_the_description_and_offers_edit_and_add_people(cx: &mut TestAppContext) {
    let (s, panel, vcx) = setup(cx);
    vcx.update(|window, cx| window.draw(cx).clear(cx));
    // Without admin neither button shows.
    assert!(vcx.debug_bounds("details-edit").is_none());
    s.update(vcx, |s, cx| {
        s.admin = true;
        let mut c = conv("C1", "launch");
        c.purpose = Arc::from("Plans for the launch");
        s.state.conversations.insert(c.id.clone(), c);
        s.open = Some(cid("C1"));
        cx.notify();
    });
    vcx.run_until_parked();
    panel.read_with(vcx, |p, cx| {
        assert_eq!(
            p.about(cx).and_then(|a| a.purpose).as_deref(),
            Some("Plans for the launch")
        );
    });
    let seen = Arc::new(std::sync::Mutex::new(Vec::new()));
    let sink = seen.clone();
    let sub = vcx.update(|_, cx| {
        cx.subscribe(&panel, move |_, ev: &ChannelDetailsEvent, _| {
            sink.lock().unwrap().push(ev.clone());
        })
    });
    std::mem::forget(sub);
    vcx.update(|window, cx| window.draw(cx).clear(cx));
    assert!(vcx.debug_bounds("details-about-purpose").is_some());
    let b = vcx.debug_bounds("details-edit").expect("edit");
    vcx.simulate_click(b.center(), gpui::Modifiers::none());
    // The About tab's Leave channel is the board's danger action.
    let b = vcx.debug_bounds("details-leave").expect("leave");
    vcx.simulate_click(b.center(), gpui::Modifiers::none());
    panel.update(vcx, |p, cx| p.set_tab(DetailsTab::Members, cx));
    vcx.update(|window, cx| window.draw(cx).clear(cx));
    let b = vcx.debug_bounds("details-add-people").expect("add people");
    vcx.simulate_click(b.center(), gpui::Modifiers::none());
    panel.update(vcx, |p, cx| p.set_tab(DetailsTab::Settings, cx));
    vcx.update(|window, cx| window.draw(cx).clear(cx));
    let b = vcx.debug_bounds("details-archive").expect("archive");
    vcx.simulate_click(b.center(), gpui::Modifiers::none());
    // The Settings tab's Rename opens the channel editor.
    let b = vcx.debug_bounds("details-rename").expect("rename");
    vcx.simulate_click(b.center(), gpui::Modifiers::none());
    assert_eq!(
        *seen.lock().unwrap(),
        [
            ChannelDetailsEvent::Edit,
            ChannelDetailsEvent::Leave,
            ChannelDetailsEvent::Invite,
            ChannelDetailsEvent::Archive,
            ChannelDetailsEvent::Edit,
        ]
    );
}

/// With presence known, the people online sit under an "Online · N" caption;
/// there is no "Away" caption when nobody is known to be away.
#[gpui::test]
fn members_online_come_first_under_a_caption(cx: &mut TestAppContext) {
    let (_s, panel, vcx) = setup(cx);
    panel.update(vcx, |p, cx| p.set_tab(DetailsTab::Members, cx));
    vcx.update(|window, cx| window.draw(cx).clear(cx));
    let caption = vcx
        .debug_bounds("details-members-online")
        .expect("the online caption");
    assert!(vcx.debug_bounds("details-members-away").is_none());
    let first = vcx.debug_bounds("details-member").expect("a member row");
    assert!(caption.top() <= first.top());
}

/// Records what the member menu asked for.
#[derive(Default)]
struct Asked {
    messages: Vec<domain::UserId>,
    profiles: Vec<domain::UserId>,
}

impl ChannelDetailsSource for MenuSrc {
    fn details_state(&self) -> &WorkspaceState {
        &self.inner.state
    }
    fn details_conversation(&self) -> Option<&ConversationId> {
        self.inner.open.as_ref()
    }
    fn details_message(&mut self, user: domain::UserId, _cx: &mut gpui::App) {
        self.asked.messages.push(user);
    }
    fn details_profile(&mut self, user: domain::UserId, _cx: &mut gpui::App) {
        self.asked.profiles.push(user);
    }
    fn details_can_remove(&self, user: &domain::UserId) -> bool {
        self.can_remove && *user != uid("u1")
    }
}

struct MenuSrc {
    inner: Src,
    asked: Asked,
    /// The source lets people be removed from the channel.
    can_remove: bool,
}

impl NotifyControls for MenuSrc {}

fn menu_setup(
    cx: &mut TestAppContext,
    open_direct: bool,
) -> (
    Entity<MenuSrc>,
    Entity<ChannelDetailsPanel<MenuSrc>>,
    &mut VisualTestContext,
) {
    cx.update(|cx| {
        themes::init_default(cx);
        components::init(cx);
    });
    let mut inner = src();
    inner.state.caps.open_direct = open_direct;
    let s = cx.new(|_| MenuSrc {
        inner,
        asked: Asked::default(),
        can_remove: false,
    });
    let s2 = s.clone();
    let (panel, vcx) = cx.add_window_view(move |_, cx| ChannelDetailsPanel::new(s2, cx));
    panel.update(vcx, |p, cx| p.set_tab(DetailsTab::Members, cx));
    vcx.update(|window, cx| window.draw(cx).clear(cx));
    (s, panel, vcx)
}

fn click(vcx: &mut VisualTestContext, sel: &'static str) {
    let b = vcx
        .debug_bounds(sel)
        .unwrap_or_else(|| panic!("{sel} is drawn"));
    vcx.simulate_click(b.center(), gpui::Modifiers::none());
    vcx.run_until_parked();
    vcx.update(|window, cx| window.draw(cx).clear(cx));
}

/// Board ChannelDetails: each member row ends in a "Member options" button
/// whose menu offers Message (when a direct message can be opened) and View
/// profile; Escape closes it.
#[gpui::test]
fn the_member_menu_messages_a_person_or_shows_their_profile(cx: &mut TestAppContext) {
    let (s, _panel, vcx) = menu_setup(cx, true);
    assert!(vcx.debug_bounds("details-member-menu").is_none());
    click(vcx, "details-member-more-u2");
    assert!(vcx.debug_bounds("details-member-menu").is_some());
    click(vcx, "details-member-message");
    // A pick closes the menu.
    assert!(vcx.debug_bounds("details-member-menu").is_none());
    click(vcx, "details-member-more-u3");
    click(vcx, "details-member-profile");
    s.read_with(vcx, |s, _| {
        assert_eq!(s.asked.messages, [uid("u2")]);
        assert_eq!(s.asked.profiles, [uid("u3")]);
    });
    // Escape closes the menu (and leaves the panel open).
    click(vcx, "details-member-more-u4");
    vcx.simulate_keystrokes("escape");
    vcx.update(|window, cx| window.draw(cx).clear(cx));
    assert!(vcx.debug_bounds("details-member-menu").is_none());
}

/// No Message for yourself, nor when the provider cannot open a direct
/// message with someone you have none with; View profile stays.
#[gpui::test]
fn the_member_menu_hides_message_when_it_cannot_be_sent(cx: &mut TestAppContext) {
    let (_s, _panel, vcx) = menu_setup(cx, true);
    click(vcx, "details-member-more-u1");
    assert!(vcx.debug_bounds("details-member-message").is_none());
    assert!(vcx.debug_bounds("details-member-profile").is_some());
}

#[gpui::test]
fn the_member_menu_hides_message_without_open_direct(cx: &mut TestAppContext) {
    let (_s, _panel, vcx) = menu_setup(cx, false);
    click(vcx, "details-member-more-u2");
    assert!(vcx.debug_bounds("details-member-message").is_none());
    assert!(vcx.debug_bounds("details-member-profile").is_some());
}

/// A second click on the open menu's own button closes it (the press outside
/// the menu must not let the click reopen it); another person's button
/// moves the menu to them.
#[gpui::test]
fn clicking_the_open_menus_button_closes_it(cx: &mut TestAppContext) {
    let (_s, panel, vcx) = menu_setup(cx, true);
    click(vcx, "details-member-more-u2");
    assert!(vcx.debug_bounds("details-member-menu").is_some());
    click(vcx, "details-member-more-u2");
    assert!(vcx.debug_bounds("details-member-menu").is_none());
    // Closed, the same button opens it again.
    click(vcx, "details-member-more-u2");
    assert!(vcx.debug_bounds("details-member-menu").is_some());
    click(vcx, "details-member-more-u3");
    panel.read_with(vcx, |p, _| assert_eq!(p.member_menu(), Some(&uid("u3"))));
}

/// Board ChannelDetails "Show all 42 members": with only the recent authors
/// held and a provider that can list the channel, the link asks for the whole
/// list once; it is not offered without that or when the list is held.
#[gpui::test]
fn show_all_members_asks_for_the_whole_list_once(cx: &mut TestAppContext) {
    cx.update(|cx| {
        themes::init_default(cx);
        components::init(cx);
    });
    let mut base = recent_src(&["u2", "u3"]);
    base.list = true;
    let s = cx.new(|_| base);
    let s2 = s.clone();
    let (panel, vcx) = cx.add_window_view(move |_, cx| ChannelDetailsPanel::new(s2, cx));
    panel.update(vcx, |p, cx| p.set_tab(DetailsTab::Members, cx));
    vcx.update(|window, cx| window.draw(cx).clear(cx));
    assert!(vcx.debug_bounds("details-members-show-all").is_some());
    // The link stands in for the "full list is not available" note.
    assert!(vcx.debug_bounds("details-members-recent").is_none());
    click(vcx, "details-members-show-all");
    assert_eq!(s.read_with(vcx, |s, _| s.loads), 1);
    // Asked: the link goes while the answer is on its way.
    assert!(vcx.debug_bounds("details-members-show-all").is_none());

    // The provider cannot list members: no link.
    let s = cx.new(|_| recent_src(&["u2", "u3"]));
    let (panel, vcx) = cx.add_window_view(move |_, cx| ChannelDetailsPanel::new(s, cx));
    panel.update(vcx, |p, cx| p.set_tab(DetailsTab::Members, cx));
    vcx.update(|window, cx| window.draw(cx).clear(cx));
    assert!(vcx.debug_bounds("details-members-show-all").is_none());

    // The whole list is held: no link.
    let mut base = src();
    base.list = true;
    let s = cx.new(|_| base);
    let (panel, vcx) = cx.add_window_view(move |_, cx| ChannelDetailsPanel::new(s, cx));
    panel.update(vcx, |p, cx| p.set_tab(DetailsTab::Members, cx));
    vcx.update(|window, cx| window.draw(cx).clear(cx));
    assert!(vcx.debug_bounds("details-members-show-all").is_none());
}

/// The member menu's "Remove from channel" is offered only where the source
/// allows it for that person; picking it closes the menu and tells the host
/// (which asks before removing).
#[gpui::test]
fn the_member_menu_offers_remove_only_when_allowed(cx: &mut TestAppContext) {
    let (s, panel, vcx) = menu_setup(cx, true);
    click(vcx, "details-member-more-u2");
    assert!(vcx.debug_bounds("details-member-remove").is_none());
    click(vcx, "details-member-more-u2");

    s.update(vcx, |s, _| s.can_remove = true);
    let seen = Arc::new(std::sync::Mutex::new(Vec::new()));
    let sink = seen.clone();
    let sub = vcx.update(|_, cx| {
        cx.subscribe(&panel, move |_, ev: &ChannelDetailsEvent, _| {
            sink.lock().unwrap().push(ev.clone());
        })
    });
    std::mem::forget(sub);
    click(vcx, "details-member-more-u2");
    assert!(vcx.debug_bounds("details-member-remove").is_some());
    click(vcx, "details-member-remove");
    assert!(vcx.debug_bounds("details-member-menu").is_none());
    assert_eq!(
        *seen.lock().unwrap(),
        [ChannelDetailsEvent::RemoveMember(uid("u2"))]
    );
    // Not for yourself.
    click(vcx, "details-member-more-u1");
    assert!(vcx.debug_bounds("details-member-remove").is_none());
}

#[gpui::test]
fn the_member_menu_items_are_named(cx: &mut TestAppContext) {
    let (_s, _panel, vcx) = menu_setup(cx, true);
    click(vcx, "details-member-more-u2");
    assert_eq!(common::menu_item_names(vcx), ["Message", "View profile"]);
}

#[gpui::test]
fn the_copied_mark_stays_with_the_link_it_copied(cx: &mut TestAppContext) {
    let (s, _panel, vcx) = setup(cx);
    s.update(vcx, |s, cx| {
        s.link = true;
        let mut other = conv("G2", "other");
        other.kind = ConversationKind::Group;
        s.state.conversations.insert(other.id.clone(), other);
        cx.notify();
    });
    vcx.run_until_parked();
    let row = vcx
        .debug_bounds("details-about-copy-link")
        .expect("Copy link");
    vcx.simulate_click(row.center(), gpui::Modifiers::none());
    vcx.run_until_parked();
    assert!(vcx.debug_bounds("copy-feedback-check").is_some());
    s.update(vcx, |s, cx| {
        s.open = Some(cid("G2"));
        cx.notify();
    });
    vcx.run_until_parked();
    assert!(vcx.debug_bounds("details-about-copy-link").is_some());
    assert!(vcx.debug_bounds("copy-feedback-check").is_none());
    assert!(vcx.debug_bounds("copy-feedback-live").is_none());
}

/// A member row stacks the name (`font.size.md`) over the title
/// (`font.size.xs`): it holds both line boxes, and is 44 px when they fit.
#[gpui::test]
fn a_member_row_holds_both_lines(cx: &mut TestAppContext) {
    let (_s, panel, vcx) = setup(cx);
    panel.update(vcx, |p, cx| p.set_tab(DetailsTab::Members, cx));
    for (style, height) in [
        (r#""font.size.md": 10, "font.size.xs": 9"#, 44.0),
        // 39 px of name over 29 px of title.
        (r#""font.size.md": 24, "font.size.xs": 18"#, 68.0),
    ] {
        vcx.update(|_, cx| common::apply_theme(cx, style));
        vcx.update(|w, cx| w.draw(cx).clear(cx));
        let row = vcx.debug_bounds("details-member").expect("a member row");
        assert_eq!(row.size.height, gpui::px(height), "{style}");
    }
}

#[gpui::test]
fn a_member_menu_row_holds_the_themes_text(cx: &mut TestAppContext) {
    let (_s, _panel, vcx) = menu_setup(cx, true);
    click(vcx, "details-member-more-u2");
    vcx.update(|_, cx| common::apply_theme(cx, r#""font.size.sm": 20"#));
    vcx.update(|w, cx| w.draw(cx).clear(cx));
    let row = vcx
        .debug_bounds("details-member-message")
        .expect("menu row");
    assert_eq!(row.size.height, gpui::px(32.0));
}
