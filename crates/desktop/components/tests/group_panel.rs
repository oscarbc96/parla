//! The user group panel: handle, name, description, member count and the
//! virtualized member list, with its loading, failed and gone states.

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;

use components::{GroupBody, GroupPanel, GroupPanelEvent, GroupSource, group_model};
use domain::test_support::{member, uid};
use domain::{GroupMembers, UserGroup, WorkspaceState};
use gpui::{AppContext as _, Entity, Focusable as _, TestAppContext, VisualTestContext};
use settings::WorkspaceKey;

struct Src {
    state: WorkspaceState,
    rev: u64,
}

impl GroupSource for Src {
    fn group_state(&self) -> &WorkspaceState {
        &self.state
    }
    fn members_revision(&self) -> u64 {
        self.rev
    }
}

fn state(description: &str, slot: Option<GroupMembers>) -> WorkspaceState {
    let mut s = WorkspaceState::new(WorkspaceKey::new("fake", "w1"), 200);
    s.members.insert(uid("u1"), member("u1", "Zoe Lang"));
    s.members.insert(uid("u2"), member("u2", "ana Reyes"));
    s.user_groups.insert(
        "S1".into(),
        UserGroup {
            id: "S1".into(),
            handle: "eng".into(),
            name: "Engineering".into(),
            member_count: 2,
            is_member: false,
            description: description.into(),
        },
    );
    s.user_group_members = slot;
    s
}

fn ready() -> Option<GroupMembers> {
    Some(GroupMembers {
        id: "S1".into(),
        members: Some(vec![uid("u1"), uid("u2"), uid("u9")]),
        failed: false,
    })
}

type Events = Rc<RefCell<Vec<GroupPanelEvent>>>;

fn setup<'a>(
    cx: &'a mut TestAppContext,
    st: WorkspaceState,
    id: &str,
) -> (
    Entity<Src>,
    Entity<GroupPanel<Src>>,
    Events,
    &'a mut VisualTestContext,
) {
    cx.update(|cx| {
        themes::init_default(cx);
        components::init(cx);
        i18n::gpui::init(cx, &[components::catalog()], i18n::LocalePref::System);
        i18n::gpui::set_pref(cx, i18n::LocalePref::Code("en".parse().unwrap()));
    });
    let src = cx.new(|_| Src { state: st, rev: 1 });
    let s = src.clone();
    let id: Arc<str> = id.into();
    let (view, vcx) = cx.add_window_view(move |_w, cx| GroupPanel::new(s, id, cx));
    let log = Rc::new(RefCell::new(Vec::new()));
    let l = log.clone();
    vcx.update(|_, cx| {
        cx.subscribe(&view, move |_, ev: &GroupPanelEvent, _| {
            l.borrow_mut().push(ev.clone())
        })
        .detach();
    });
    vcx.run_until_parked();
    vcx.update(|w, cx| w.draw(cx).clear(cx));
    (src, view, log, vcx)
}

fn draw(vcx: &mut VisualTestContext) {
    vcx.update(|w, cx| w.draw(cx).clear(cx));
    vcx.run_until_parked();
}

#[test]
fn the_model_sorts_members_by_name_and_names_unknown_ones_by_id() {
    let l = crate::common::localizer("en");
    let m = group_model(&state("Builds it", ready()), "S1", &l);
    assert_eq!(m.body, GroupBody::Ready);
    assert_eq!(&*m.handle, "@eng");
    let names: Vec<_> = m.members.iter().map(|r| r.name.to_string()).collect();
    assert_eq!(names, ["ana Reyes", "u9", "Zoe Lang"]);
    assert_eq!(
        group_model(&state("", None), "gone", &l).body,
        GroupBody::Gone
    );
    assert_eq!(
        group_model(&state("", None), "S1", &l).body,
        GroupBody::Loading
    );
}

#[gpui::test]
fn a_ready_group_shows_handle_name_description_count_and_members(cx: &mut TestAppContext) {
    let (_src, _view, _log, vcx) = setup(cx, state("Builds the product", ready()), "S1");
    for s in [
        "group-handle",
        "group-name",
        "group-description",
        "group-count",
        "group-members",
        "group-member-0",
        "group-member-2",
        "group-close",
    ] {
        assert!(vcx.debug_bounds(s).is_some(), "{s} drawn");
    }
    assert!(vcx.debug_bounds("group-member-3").is_none());
    assert!(vcx.debug_bounds("group-loading").is_none());
}

#[gpui::test]
fn an_empty_description_is_hidden(cx: &mut TestAppContext) {
    let (_src, _view, _log, vcx) = setup(cx, state("", ready()), "S1");
    assert!(vcx.debug_bounds("group-name").is_some());
    assert!(vcx.debug_bounds("group-description").is_none());
}

#[gpui::test]
fn loading_failed_and_gone_each_show_their_own_state(cx: &mut TestAppContext) {
    let (_s, _v, _l, vcx) = setup(cx, state("d", None), "S1");
    assert!(vcx.debug_bounds("group-loading").is_some());
    assert!(vcx.debug_bounds("group-members").is_none());

    let failed = Some(GroupMembers {
        id: "S1".into(),
        members: None,
        failed: true,
    });
    let (_s, _v, _l, vcx) = setup(cx, state("d", failed), "S1");
    assert!(vcx.debug_bounds("group-error").is_some());

    let (_s, _v, _l, vcx) = setup(cx, state("d", ready()), "S9");
    assert!(vcx.debug_bounds("group-gone").is_some());
    assert!(vcx.debug_bounds("group-members").is_none());
}

#[gpui::test]
fn a_group_without_members_says_so(cx: &mut TestAppContext) {
    let none = Some(GroupMembers {
        id: "S1".into(),
        members: Some(Vec::new()),
        failed: false,
    });
    let (_s, _v, _l, vcx) = setup(cx, state("d", none), "S1");
    assert!(vcx.debug_bounds("group-empty").is_some());
}

#[gpui::test]
fn a_member_row_opens_the_profile_and_close_and_escape_close(cx: &mut TestAppContext) {
    let (_src, view, log, vcx) = setup(cx, state("d", ready()), "S1");
    // Sorted: ana Reyes (u2) first.
    let b = vcx.debug_bounds("group-member-0").unwrap();
    vcx.simulate_click(b.center(), gpui::Modifiers::none());
    let b = vcx.debug_bounds("group-close").unwrap();
    vcx.simulate_click(b.center(), gpui::Modifiers::none());
    let focus = view.read_with(vcx, |v, cx| v.focus_handle(cx));
    vcx.update(|w, cx| w.focus(&focus, cx));
    vcx.simulate_keystrokes("escape");
    assert_eq!(
        *log.borrow(),
        [
            GroupPanelEvent::ViewProfile(uid("u2")),
            GroupPanelEvent::Close,
            GroupPanelEvent::Close
        ]
    );
}

#[gpui::test]
fn redraws_do_not_rebuild_the_model_and_a_new_revision_does(cx: &mut TestAppContext) {
    let (src, view, _log, vcx) = setup(cx, state("d", None), "S1");
    let first = view.read_with(vcx, |v, _| v.builds());
    for _ in 0..3 {
        draw(vcx);
    }
    assert_eq!(view.read_with(vcx, |v, _| v.builds()), first);
    src.update(vcx, |s, cx| {
        s.state.user_group_members = ready();
        s.rev += 1;
        cx.notify();
    });
    draw(vcx);
    assert_eq!(view.read_with(vcx, |v, _| v.builds()), first + 1);
    assert!(vcx.debug_bounds("group-member-0").is_some());
}
