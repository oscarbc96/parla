//! The channel admin dialogs: the provider's name rules, the edit dialog's
//! changed fields, the confirm's safe default, Enter in the invite picker and
//! the browser's row text.

use std::cell::RefCell;
use std::rc::Rc;

use components::{
    BrowseFilter, BrowseRow, BrowseSort, ChannelBrowser, ChannelBrowserEvent, ChecklistRow,
    ConfirmDialog, ConfirmEvent, EditChannelDialog, EditChannelEvent, EditField, InviteDialog,
    InviteEvent, InviteRow, NameCheck,
};
use domain::test_support::{cid, uid};
use domain::{ChannelName, NameProblem};
use gpui::{
    Entity, EventEmitter, Focusable, KeyDownEvent, Keystroke, TestAppContext, VisualTestContext,
};

/// Lowercases; refuses `!`.
fn check() -> NameCheck {
    Rc::new(|typed: &str| {
        let name = typed.trim().to_lowercase();
        let problem = if name.is_empty() {
            Some(NameProblem::Empty)
        } else if name.contains('!') {
            Some(NameProblem::Characters)
        } else {
            None
        };
        ChannelName { name, problem }
    })
}

fn init(cx: &mut TestAppContext) {
    cx.update(|cx| {
        themes::init_default(cx);
        components::init(cx);
    });
}

fn events<V: EventEmitter<E> + 'static, E: Clone + 'static>(
    v: &Entity<V>,
    vcx: &mut VisualTestContext,
) -> Rc<RefCell<Vec<E>>> {
    let log = Rc::new(RefCell::new(Vec::new()));
    let l = log.clone();
    vcx.update(|_, cx| {
        cx.subscribe(v, move |_, e: &E, _| l.borrow_mut().push(e.clone()))
            .detach()
    });
    log
}

fn focus<V: Focusable>(v: &Entity<V>, vcx: &mut VisualTestContext) {
    vcx.update(|w, cx| {
        let h = v.read(cx).focus_handle(cx);
        w.focus(&h, cx);
    });
    vcx.run_until_parked();
}

fn key(vcx: &mut VisualTestContext, k: &'static str, held: bool) {
    vcx.simulate_event(KeyDownEvent {
        keystroke: Keystroke::parse(k).unwrap(),
        is_held: held,
        prefer_character_input: false,
    });
}

#[gpui::test]
fn edit_renames_only_when_the_name_was_typed_in(cx: &mut TestAppContext) {
    init(cx);
    // The stored name differs from what the check makes of it: untouched, it
    // must not be sent back as a rename.
    let (d, vcx) =
        cx.add_window_view(|_, cx| EditChannelDialog::new("Launch", "old", "", true, check(), cx));
    let log = events::<_, EditChannelEvent>(&d, vcx);
    d.update(vcx, |d, cx| {
        d.set_field(EditField::Topic, "new", cx);
        d.save(cx);
    });
    assert_eq!(
        log.borrow().last(),
        Some(&EditChannelEvent::Save {
            name: None,
            topic: Some("new".into()),
            purpose: None,
        })
    );
    d.update(vcx, |d, cx| {
        d.set_field(EditField::Name, "Launch Day", cx);
        d.save(cx);
    });
    assert_eq!(
        log.borrow().last(),
        Some(&EditChannelEvent::Save {
            name: Some("launch day".into()),
            topic: Some("new".into()),
            purpose: None,
        })
    );
}

#[gpui::test]
fn edit_uses_the_providers_name_rules(cx: &mut TestAppContext) {
    init(cx);
    let (d, vcx) =
        cx.add_window_view(|_, cx| EditChannelDialog::new("launch", "", "", true, check(), cx));
    let log = events::<_, EditChannelEvent>(&d, vcx);
    d.update(vcx, |d, cx| {
        d.set_field(EditField::Name, "launch!", cx);
        assert_eq!(d.problem(cx), Some(NameProblem::Characters));
        d.save(cx);
    });
    assert!(log.borrow().is_empty());
}

#[gpui::test]
fn confirm_starts_on_cancel_and_ignores_held_or_modified_enter(cx: &mut TestAppContext) {
    init(cx);
    let (d, vcx) = cx.add_window_view(|_, cx| {
        ConfirmDialog::new("Archive #x?".into(), "body".into(), "Archive".into(), cx)
    });
    vcx.run_until_parked();
    let log = events::<_, ConfirmEvent>(&d, vcx);
    focus(&d, vcx);
    // A held Enter (from the menu that opened it) and Cmd+Enter do nothing.
    key(vcx, "enter", true);
    key(vcx, "cmd-enter", false);
    assert!(log.borrow().is_empty());
    // A fresh Enter activates the focused button: Cancel.
    key(vcx, "enter", false);
    assert_eq!(*log.borrow(), [ConfirmEvent::Cancel]);
}

#[gpui::test]
fn delete_confirm_shows_the_preview_and_confirms_on_enter_or_delete(cx: &mut TestAppContext) {
    init(cx);
    let (d, vcx) = cx.add_window_view(|_, cx| {
        ConfirmDialog::new("Delete message?".into(), String::new(), "Delete".into(), cx)
            .danger(true)
            .preview("delete me".into())
            .delete_confirms()
    });
    vcx.run_until_parked();
    assert!(vcx.debug_bounds("confirm-preview").is_some());
    let log = events::<_, ConfirmEvent>(&d, vcx);
    // The host focuses Delete (not Cancel): Enter and Delete confirm.
    vcx.update(|w, cx| {
        let h = d.read(cx).confirm_focus();
        w.focus(&h, cx);
    });
    vcx.run_until_parked();
    key(vcx, "enter", false);
    assert_eq!(*log.borrow(), [ConfirmEvent::Confirm]);
    log.borrow_mut().clear();
    key(vcx, "delete", false);
    assert_eq!(*log.borrow(), [ConfirmEvent::Confirm]);
    log.borrow_mut().clear();
    if cfg!(target_os = "macos") {
        key(vcx, "cmd-backspace", false);
        assert_eq!(*log.borrow(), [ConfirmEvent::Confirm]);
        log.borrow_mut().clear();
    }
    key(vcx, "escape", false);
    assert_eq!(*log.borrow(), [ConfirmEvent::Cancel]);
}

#[gpui::test]
fn enter_in_the_invite_picker_sends_the_picked_people(cx: &mut TestAppContext) {
    init(cx);
    let people = vec![
        InviteRow {
            id: uid("u2"),
            name: "Ana".into(),
            detail: "".into(),
        },
        InviteRow {
            id: uid("u3"),
            name: "Ben".into(),
            detail: "".into(),
        },
    ];
    let (d, vcx) = cx.add_window_view(move |_, cx| InviteDialog::new("Add".into(), people, cx));
    vcx.run_until_parked();
    let log = events::<_, InviteEvent>(&d, vcx);
    focus(&d, vcx);
    key(vcx, "enter", false);
    assert!(log.borrow().is_empty());
    d.update(vcx, |d, cx| d.toggle(&uid("u3"), cx));
    key(vcx, "enter", false);
    assert_eq!(*log.borrow(), [InviteEvent::Invite(vec![uid("u3")])]);
}

#[gpui::test]
fn browser_rows_carry_their_text_and_action_labels(cx: &mut TestAppContext) {
    init(cx);
    let (b, vcx) = cx.add_window_view(|_, cx| ChannelBrowser::new(cx));
    let row = |id: &str, name: &str, member: bool| BrowseRow {
        id: cid(id),
        name: name.to_string().into(),
        private: false,
        purpose: "".into(),
        members: Some(12),
        is_member: member,
        archived: false,
    };
    b.update(vcx, |b, cx| {
        b.set_page(
            vec![row("C1", "design", false), row("C2", "general", true)],
            true,
            false,
            cx,
        )
    });
    let texts = b.read_with(vcx, |b, _| b.row_texts().to_vec());
    assert_eq!(&*texts[0].action_label, "Join #design");
    assert_eq!(&*texts[0].meta, "12 members");
    assert_eq!(&*texts[1].action_label, "Open #general");
    // "Joined" is a mark beside the name, not part of the meta line.
    assert_eq!(&*texts[1].meta, "12 members");
}

/// The delete prompt names where the message goes from and shows it as a card
/// (avatar, author and time over the text) under that line (board MessageStates).
#[gpui::test]
fn the_delete_prompt_reads_its_body_before_the_message_card(cx: &mut TestAppContext) {
    init(cx);
    let card = components::DeletePreview {
        author: "Marta Vidal".into(),
        time: "09:41".into(),
        avatar: None,
        text: "Old token names are gone.".into(),
        channel: Some("#design-system".into()),
    };
    let (d, vcx) = cx.add_window_view(|_, cx| {
        ConfirmDialog::new(
            "Delete message?".into(),
            "This removes it for everyone in #design-system. It can't be undone.".into(),
            "Delete".into(),
            cx,
        )
        .danger(true)
        .preview("Old token names are gone.".into())
        .message_preview(card.clone())
        .delete_confirms()
    });
    vcx.run_until_parked();
    let preview = vcx
        .debug_bounds("confirm-preview")
        .expect("the message card");
    assert!(
        preview.size.height >= themes::metrics::LAYOUT_AVATAR_MD,
        "the card holds the 28 px avatar"
    );
    assert_eq!(
        d.read_with(vcx, |d, _| d.message_preview_data().cloned()),
        Some(card)
    );
}

#[gpui::test]
fn an_empty_preview_draws_no_box(cx: &mut TestAppContext) {
    init(cx);
    let (d, vcx) = cx.add_window_view(|_, cx| {
        ConfirmDialog::new("Delete message?".into(), String::new(), "Delete".into(), cx)
            .preview(String::new())
    });
    vcx.run_until_parked();
    assert!(vcx.debug_bounds("confirm-preview").is_none());
    assert_eq!(
        d.read_with(vcx, |d, _| d.preview_str().map(str::to_owned)),
        None
    );
}

/// The create dialog: a name the rules change is offered as a suggestion to
/// take, the description goes with Next, and the close button cancels.
#[gpui::test]
fn create_dialog_suggests_a_name_sends_the_description_and_closes(cx: &mut TestAppContext) {
    init(cx);
    let (d, vcx) = cx.add_window_view(|_, cx| components::CreateChannelDialog::new(check(), cx));
    let log = events::<_, components::CreateChannelEvent>(&d, vcx);
    d.update(vcx, |d, cx| {
        d.set_name("Launch", cx);
        d.set_purpose(" Plans ", cx);
    });
    vcx.update(|w, cx| w.draw(cx).clear(cx));
    for sel in [
        "create-channel-close",
        "create-channel-steps",
        "create-channel-purpose",
    ] {
        assert!(vcx.debug_bounds(sel).is_some(), "{sel}");
    }
    let b = vcx
        .debug_bounds("create-channel-suggestion")
        .expect("suggestion");
    vcx.simulate_click(b.center(), gpui::Modifiers::none());
    vcx.update(|w, cx| w.draw(cx).clear(cx));
    assert!(vcx.debug_bounds("create-channel-suggestion").is_none());
    d.update(vcx, |d, cx| d.submit(cx));
    let b = vcx.debug_bounds("create-channel-close").expect("close");
    vcx.simulate_click(b.center(), gpui::Modifiers::none());
    assert_eq!(
        *log.borrow(),
        [
            components::CreateChannelEvent::Create {
                name: "launch".into(),
                private: false,
                purpose: Some("Plans".into()),
            },
            components::CreateChannelEvent::Cancel,
        ]
    );
}

/// A confirmation can lead its title with an icon tile (board `.ico`); none
/// is drawn unless asked for.
#[gpui::test]
fn confirm_draws_its_icon_tile_only_when_given(cx: &mut TestAppContext) {
    init(cx);
    let (_d, vcx) = cx.add_window_view(|_, cx| {
        ConfirmDialog::new("Remove?".into(), "body".into(), "Remove".into(), cx)
            .danger(true)
            .icon(Some(components::icon::IconName::Trash))
    });
    vcx.update(|w, cx| w.draw(cx).clear(cx));
    let tile = vcx.debug_bounds("confirm-icon").expect("the icon tile");
    assert_eq!(tile.size.width, themes::metrics::LAYOUT_SUGGESTION_TILE);
    let (_d, vcx) = cx.add_window_view(|_, cx| {
        ConfirmDialog::new("Archive?".into(), "body".into(), "Archive".into(), cx)
    });
    vcx.update(|w, cx| w.draw(cx).clear(cx));
    assert!(vcx.debug_bounds("confirm-icon").is_none());
}

/// A removal lists what goes, one ticked row each, between the body and the
/// buttons.
#[gpui::test]
fn confirm_lists_the_checklist_rows(cx: &mut TestAppContext) {
    init(cx);
    let (_d, vcx) = cx.add_window_view(|_, cx| {
        ConfirmDialog::new("Remove?".into(), "body".into(), "Remove".into(), cx)
            .danger(true)
            .checklist(vec!["Caches".into(), "Drafts".into()])
    });
    vcx.run_until_parked();
    vcx.update(|w, cx| w.draw(cx).clear(cx));
    let a = vcx.debug_bounds("confirm-checklist-0").expect("first row");
    let b = vcx.debug_bounds("confirm-checklist-1").expect("second row");
    assert!(a.origin.y < b.origin.y);
    let ok = vcx.debug_bounds("confirm-checklist").unwrap();
    assert!(vcx.debug_bounds("confirm-checklist-2").is_none());
    let _ = ok;
}

/// A long row label wraps inside the list instead of running out of it.
#[gpui::test]
fn confirm_wraps_a_long_checklist_row(cx: &mut TestAppContext) {
    init(cx);
    let (_d, vcx) = cx.add_window_view(|_, cx| {
        ConfirmDialog::new("Remove?".into(), String::new(), "Remove".into(), cx)
            .checklist(vec!["Caches".into(), "word ".repeat(200)])
    });
    vcx.run_until_parked();
    vcx.update(|w, cx| w.draw(cx).clear(cx));
    let short = vcx.debug_bounds("confirm-checklist-0").expect("first row");
    let long = vcx.debug_bounds("confirm-checklist-1").expect("second row");
    assert!(
        long.size.height > short.size.height,
        "{long:?} should be taller than {short:?}"
    );
}

/// An optional checklist row starts unticked and toggles on a click; a fixed
/// row stays ticked.
#[gpui::test]
fn confirm_optional_row_toggles(cx: &mut TestAppContext) {
    init(cx);
    let (d, vcx) = cx.add_window_view(|_, cx| {
        ConfirmDialog::new("Remove?".into(), String::new(), "Remove".into(), cx)
            .danger(true)
            .checklist_rows(vec![
                ChecklistRow::fixed("Caches".into()),
                ChecklistRow::optional("Settings".into(), false),
            ])
    });
    vcx.run_until_parked();
    assert_eq!(d.read_with(vcx, |d, _| d.ticked()), [true, false]);
    let click = |vcx: &mut VisualTestContext, sel: &'static str| {
        vcx.update(|w, cx| w.draw(cx).clear(cx));
        let b = vcx.debug_bounds(sel).expect("row drawn");
        vcx.simulate_click(b.center(), gpui::Modifiers::none());
        vcx.run_until_parked();
    };
    click(vcx, "confirm-checklist-1");
    assert_eq!(d.read_with(vcx, |d, _| d.ticked()), [true, true]);
    click(vcx, "confirm-checklist-1");
    assert_eq!(d.read_with(vcx, |d, _| d.ticked()), [true, false]);
    click(vcx, "confirm-checklist-0");
    assert_eq!(d.read_with(vcx, |d, _| d.ticked()), [true, false], "fixed");
}

/// The extra button (Export settings first) reports itself and leaves the
/// answer open.
#[gpui::test]
fn confirm_extra_button_emits_extra(cx: &mut TestAppContext) {
    init(cx);
    let (d, vcx) = cx.add_window_view(|_, cx| {
        ConfirmDialog::new("Remove?".into(), String::new(), "Remove".into(), cx)
            .subtitle("Before uninstalling".into())
            .extra("Export".into())
    });
    vcx.run_until_parked();
    let log = events::<_, ConfirmEvent>(&d, vcx);
    vcx.update(|w, cx| w.draw(cx).clear(cx));
    assert!(vcx.debug_bounds("confirm-subtitle").is_some());
    let b = vcx.debug_bounds("confirm-extra").expect("extra button");
    vcx.simulate_click(b.center(), gpui::Modifiers::none());
    assert_eq!(*log.borrow(), [ConfirmEvent::Extra]);
}

/// With a name to type, the dialog opens in the field and confirms only once
/// the name matches (case and outer spaces ignored).
#[gpui::test]
fn confirm_waits_for_the_typed_name(cx: &mut TestAppContext) {
    init(cx);
    let (d, vcx) = cx.add_window_view(|_, cx| {
        ConfirmDialog::new("Remove?".into(), "body".into(), "Remove".into(), cx)
            .danger(true)
            .require_typed("Acme Ops".into(), cx)
    });
    vcx.run_until_parked();
    let log = events::<_, ConfirmEvent>(&d, vcx);
    focus(&d, vcx);
    vcx.update(|w, cx| w.draw(cx).clear(cx));
    let ok = vcx.debug_bounds("confirm-ok").unwrap();
    vcx.simulate_click(ok.center(), gpui::Modifiers::none());
    assert!(log.borrow().is_empty(), "off before the name is typed");
    vcx.simulate_input("acme ops ");
    vcx.run_until_parked();
    assert!(d.read_with(vcx, |d, cx| d.can_confirm(cx)));
    vcx.update(|w, cx| w.draw(cx).clear(cx));
    let ok = vcx.debug_bounds("confirm-ok").unwrap();
    vcx.simulate_click(ok.center(), gpui::Modifiers::none());
    assert_eq!(*log.borrow(), [ConfirmEvent::Confirm]);
}

fn browse_row(id: &str, name: &str, members: Option<u32>, member: bool) -> BrowseRow {
    BrowseRow {
        id: cid(id),
        name: name.to_string().into(),
        private: false,
        purpose: "".into(),
        members,
        is_member: member,
        archived: false,
    }
}

fn archived_row(id: &str, name: &str) -> BrowseRow {
    BrowseRow {
        archived: true,
        ..browse_row(id, name, Some(3), false)
    }
}

fn shown(b: &Entity<ChannelBrowser>, vcx: &mut VisualTestContext) -> Vec<String> {
    b.read_with(vcx, |b, _| {
        b.shown_rows().map(|r| r.name.to_string()).collect()
    })
}

#[gpui::test]
fn browser_filters_and_sorts_the_loaded_pages_and_more_keeps_them(cx: &mut TestAppContext) {
    init(cx);
    let (b, vcx) = cx.add_window_view(|_, cx| ChannelBrowser::new(cx));
    b.update(vcx, |b, cx| {
        b.set_page(
            vec![
                browse_row("C1", "design", Some(4), false),
                browse_row("C2", "general", Some(40), true),
                browse_row("C3", "announce", None, false),
            ],
            true,
            true,
            cx,
        )
    });
    assert_eq!(shown(&b, vcx), ["design", "general", "announce"]);
    b.update(vcx, |b, cx| b.set_filter(BrowseFilter::NotJoined, cx));
    assert_eq!(shown(&b, vcx), ["design", "announce"]);
    b.update(vcx, |b, cx| b.set_sort(BrowseSort::Name, cx));
    assert_eq!(shown(&b, vcx), ["announce", "design"]);
    b.update(vcx, |b, cx| b.set_sort(BrowseSort::Members, cx));
    assert_eq!(
        shown(&b, vcx),
        ["design", "announce"],
        "unknown counts last"
    );
    // The next page goes through the same filter and order.
    b.update(vcx, |b, cx| {
        b.set_page(
            vec![
                browse_row("C4", "big-room", Some(90), false),
                browse_row("C5", "mine", Some(99), true),
            ],
            false,
            false,
            cx,
        )
    });
    assert_eq!(shown(&b, vcx), ["big-room", "design", "announce"]);
    b.update(vcx, |b, cx| b.set_filter(BrowseFilter::Joined, cx));
    assert_eq!(shown(&b, vcx), ["mine", "general"]);
    // A new query keeps the filter and the order.
    b.update(vcx, |b, cx| {
        b.set_page(
            vec![
                browse_row("C6", "a", Some(1), true),
                browse_row("C7", "b", Some(2), true),
            ],
            true,
            false,
            cx,
        )
    });
    assert_eq!(shown(&b, vcx), ["b", "a"]);
}

#[gpui::test]
fn browser_says_when_it_filters_only_the_loaded_pages(cx: &mut TestAppContext) {
    init(cx);
    let (b, vcx) = cx.add_window_view(|_, cx| ChannelBrowser::new(cx));
    b.update(vcx, |b, cx| {
        b.set_page(
            vec![browse_row("C1", "design", Some(4), false)],
            true,
            true,
            cx,
        )
    });
    vcx.run_until_parked();
    assert!(
        vcx.debug_bounds("browse-within-loaded").is_none(),
        "the server's own order and every channel: nothing to say"
    );
    b.update(vcx, |b, cx| b.set_sort(BrowseSort::Name, cx));
    vcx.run_until_parked();
    assert!(vcx.debug_bounds("browse-within-loaded").is_some());
    b.update(vcx, |b, cx| b.set_page(vec![], false, false, cx));
    vcx.run_until_parked();
    assert!(
        vcx.debug_bounds("browse-within-loaded").is_none(),
        "every page is loaded"
    );
}

#[gpui::test]
fn browser_chips_filter_and_join_acts_on_the_row_shown(cx: &mut TestAppContext) {
    init(cx);
    let (b, vcx) = cx.add_window_view(|_, cx| ChannelBrowser::new(cx));
    let log = events::<ChannelBrowser, ChannelBrowserEvent>(&b, vcx);
    b.update(vcx, |b, cx| {
        b.set_page(
            vec![
                browse_row("C2", "general", Some(40), true),
                browse_row("C1", "design", Some(4), false),
            ],
            true,
            false,
            cx,
        )
    });
    vcx.run_until_parked();
    let chip = vcx
        .debug_bounds("browse-filter-not-joined")
        .expect("the Not joined chip");
    vcx.simulate_click(chip.center(), gpui::Modifiers::none());
    vcx.run_until_parked();
    assert_eq!(b.read_with(vcx, |b, _| b.filter()), BrowseFilter::NotJoined);
    let join = vcx.debug_bounds("browse-join-0").expect("design's Join");
    vcx.simulate_click(join.center(), gpui::Modifiers::none());
    assert!(log.borrow().contains(&ChannelBrowserEvent::Join(cid("C1"))));
    // The sort menu picks by click.
    let sort = vcx.debug_bounds("browse-sort").expect("the sort button");
    vcx.simulate_click(sort.center(), gpui::Modifiers::none());
    vcx.run_until_parked();
    let name = vcx.debug_bounds("browse-sort-name").expect("Name");
    vcx.simulate_click(name.center(), gpui::Modifiers::none());
    vcx.run_until_parked();
    assert_eq!(b.read_with(vcx, |b, _| b.sort()), BrowseSort::Name);
    assert!(vcx.debug_bounds("browse-sort-list").is_none());
}

#[gpui::test]
fn the_archived_chip_asks_the_host_for_another_list_and_unarchive_acts_on_a_row(
    cx: &mut TestAppContext,
) {
    init(cx);
    let (b, vcx) = cx.add_window_view(|_, cx| ChannelBrowser::new(cx));
    let log = events::<ChannelBrowser, ChannelBrowserEvent>(&b, vcx);
    b.update(vcx, |b, cx| {
        b.set_page(
            vec![browse_row("C1", "design", Some(4), false)],
            true,
            false,
            cx,
        )
    });
    vcx.run_until_parked();
    // Another chip among the active ones never asks the host.
    b.update(vcx, |b, cx| b.set_filter(BrowseFilter::Joined, cx));
    assert!(log.borrow().is_empty());
    let chip = vcx
        .debug_bounds("browse-filter-archived")
        .expect("the Archived chip");
    vcx.simulate_click(chip.center(), gpui::Modifiers::none());
    vcx.run_until_parked();
    assert_eq!(b.read_with(vcx, |b, _| b.filter()), BrowseFilter::Archived);
    assert_eq!(*log.borrow(), [ChannelBrowserEvent::Archived(true)]);
    // The rows are dropped until the host answers.
    assert!(shown(&b, vcx).is_empty());
    b.update(vcx, |b, cx| {
        b.set_page(
            vec![
                archived_row("C8", "old-launch"),
                archived_row("C9", "retro"),
            ],
            true,
            false,
            cx,
        )
    });
    vcx.run_until_parked();
    assert_eq!(shown(&b, vcx), ["old-launch", "retro"]);
    let texts = b.read_with(vcx, |b, _| b.row_texts().to_vec());
    assert_eq!(&*texts[0].action, "Unarchive");
    assert_eq!(&*texts[0].action_label, "Unarchive #old-launch");
    assert!(vcx.debug_bounds("browse-archived-0").is_some());
    assert!(vcx.debug_bounds("browse-joined-0").is_none());
    let un = vcx
        .debug_bounds("browse-unarchive-1")
        .expect("retro's Unarchive");
    vcx.simulate_click(un.center(), gpui::Modifiers::none());
    assert!(
        log.borrow()
            .contains(&ChannelBrowserEvent::Unarchive(cid("C9")))
    );
    let texts = b.read_with(vcx, |b, _| b.row_texts().to_vec());
    assert_eq!(&*texts[1].action, "Unarchiving…");
    // One at a time.
    let other = vcx
        .debug_bounds("browse-unarchive-0")
        .expect("old-launch's Unarchive");
    vcx.simulate_click(other.center(), gpui::Modifiers::none());
    let count = log
        .borrow()
        .iter()
        .filter(|e| matches!(e, ChannelBrowserEvent::Unarchive(_)))
        .count();
    assert_eq!(count, 1);
    // Leaving the chip asks for the active channels again.
    b.update(vcx, |b, cx| b.set_filter(BrowseFilter::All, cx));
    assert_eq!(
        log.borrow().last(),
        Some(&ChannelBrowserEvent::Archived(false))
    );
}

#[gpui::test]
fn the_active_chips_never_show_an_archived_row(cx: &mut TestAppContext) {
    init(cx);
    let (b, vcx) = cx.add_window_view(|_, cx| ChannelBrowser::new(cx));
    b.update(vcx, |b, cx| {
        b.set_page(
            vec![
                browse_row("C1", "design", Some(4), false),
                archived_row("C8", "old-launch"),
            ],
            true,
            false,
            cx,
        )
    });
    assert_eq!(shown(&b, vcx), ["design"]);
}
