//! The share picker (board ScreenShare): its sources and choice, what it
//! draws, and the presenter pill.

use std::cell::RefCell;
use std::rc::Rc;

use components::{
    ShareChoice, ShareDisplay, ShareList, SharePickerEvent as P, SharePickerModel, ShareSource,
    ShareTab, ShareWindow, share_picker, share_pill,
};
use gpui::{
    Context, FocusHandle, IntoElement, Modifiers, ParentElement as _, Render, Styled as _,
    TestAppContext, Window, div,
};

fn display(id: u32, main: bool) -> ShareDisplay {
    ShareDisplay {
        id,
        width: 2560,
        height: 1440,
        main,
    }
}

fn window(id: u32, app: &str, title: &str) -> ShareWindow {
    ShareWindow {
        id,
        app: app.to_string().into(),
        title: title.to_string().into(),
    }
}

fn listed() -> SharePickerModel {
    let mut m = SharePickerModel::loading();
    m.set_sources(
        vec![display(2, false), display(1, true)],
        vec![window(7, "Editor", "theme.rs"), window(8, "Terminal", "")],
    );
    m
}

#[test]
fn a_thumbnail_replaces_the_old_one_and_is_handed_back() {
    let image = || {
        components::frame_image(2, 2, vec![255; 16]).expect("an image")
    };
    let mut m = listed();
    let source = ShareSource::Display(1);
    assert!(m.thumbnail(source).is_none());
    let first = image();
    assert!(m.set_thumbnails(vec![(source, first.clone())]).is_empty());
    let old = m.set_thumbnails(vec![(source, image())]);
    assert_eq!(old.len(), 1, "the replaced image is released");
    assert_eq!(old[0].id, first.id);
    assert_eq!(m.take_thumbnails().len(), 1);
    assert!(m.thumbnail(source).is_none());
}

#[test]
fn the_picker_lists_the_main_display_first_and_chooses_it() {
    let m = SharePickerModel::loading();
    assert_eq!(m.list, ShareList::Loading);
    assert_eq!(m.choice(), None, "nothing to share while listing");

    let m = listed();
    assert_eq!(m.list, ShareList::Ready);
    assert_eq!(m.displays.iter().map(|d| d.id).collect::<Vec<_>>(), [1, 2]);
    assert_eq!(
        m.choice(),
        Some(ShareChoice {
            source: ShareSource::Display(1),
            show_cursor: true,
            hide_own: true,
        })
    );
}

#[test]
fn tabs_choices_and_options_change_what_share_starts() {
    let mut m = listed();
    assert!(m.apply(P::Tab(ShareTab::Window)));
    assert_eq!(m.selected, Some(ShareSource::Window(7)), "the first window");
    assert!(m.apply(P::Select(ShareSource::Window(8))));
    assert!(!m.apply(P::Select(ShareSource::Window(99))), "not listed");
    assert!(m.apply(P::ToggleCursor));
    assert!(m.apply(P::ToggleHideOwn));
    assert_eq!(
        m.choice(),
        Some(ShareChoice {
            source: ShareSource::Window(8),
            show_cursor: false,
            hide_own: false,
        })
    );
    assert!(!m.apply(P::Share), "Share and Cancel are the host's");
    assert!(m.apply(P::Tab(ShareTab::Screen)));
    assert_eq!(m.selected, Some(ShareSource::Display(1)));

    // A new listing keeps a choice still listed.
    m.apply(P::Select(ShareSource::Display(2)));
    m.set_sources(vec![display(1, true), display(2, false)], Vec::new());
    assert_eq!(m.selected, Some(ShareSource::Display(2)));
    m.set_failed();
    assert_eq!(m.choice(), None);
}

#[gpui::test]
fn sources_are_named_like_the_board(cx: &mut TestAppContext) {
    cx.update(|cx| {
        themes::init_default(cx);
        components::init(cx);
    });
    let m = listed();
    cx.update(|cx| {
        assert_eq!(m.source_name(ShareSource::Display(1), cx), "Display 1");
        assert_eq!(m.source_name(ShareSource::Display(2), cx), "Display 2");
        assert_eq!(
            m.source_name(ShareSource::Window(7), cx),
            "Editor · theme.rs"
        );
        assert_eq!(
            m.source_name(ShareSource::Window(8), cx),
            "Terminal",
            "an untitled window is its application"
        );
    });
}

struct Host {
    /// `None`: the pill alone.
    model: Option<SharePickerModel>,
    focus: FocusHandle,
    events: Rc<RefCell<Vec<P>>>,
    sharing: bool,
    stops: Rc<RefCell<usize>>,
}

impl Render for Host {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let events = self.events.clone();
        let stops = self.stops.clone();
        div()
            .relative()
            .size_full()
            .children(
                self.sharing
                    .then(|| share_pill("Display 1", move |_, _| *stops.borrow_mut() += 1, cx)),
            )
            .children(self.model.as_ref().map(|m| {
                share_picker(
                    m,
                    &self.focus,
                    move |e, _, _| events.borrow_mut().push(e),
                    cx,
                )
            }))
    }
}

#[gpui::test]
fn the_picker_draws_the_sources_and_reports_what_is_pressed(cx: &mut TestAppContext) {
    cx.update(|cx| {
        themes::init_default(cx);
        components::init(cx);
    });
    let events = Rc::new(RefCell::new(Vec::new()));
    let stops = Rc::new(RefCell::new(0));
    let (e, s) = (events.clone(), stops.clone());
    let (_v, vcx) = cx.add_window_view(move |_, cx| Host {
        model: Some(listed()),
        focus: cx.focus_handle(),
        events: e,
        sharing: false,
        stops: s,
    });
    vcx.run_until_parked();
    for id in [
        "share-picker",
        "share-tab-screen",
        "share-tab-window",
        "share-display-0",
        "share-display-1",
        "share-hide-own",
        "share-cursor",
        "share-start",
    ] {
        assert!(vcx.debug_bounds(id).is_some(), "{id} is drawn");
    }
    assert!(vcx.debug_bounds("share-window-0").is_none(), "Window tab");
    let mut click = |id: &'static str| {
        let b = vcx.debug_bounds(id).unwrap();
        vcx.simulate_click(b.center(), Modifiers::none());
        vcx.run_until_parked();
    };
    click("share-display-1");
    click("share-tab-window");
    click("share-cursor");
    click("share-start");
    click("share-cancel");
    assert_eq!(
        *events.borrow(),
        [
            P::Select(ShareSource::Display(2)),
            P::Tab(ShareTab::Window),
            P::ToggleCursor,
            P::Share,
            P::Cancel,
        ]
    );

    let (e, s) = (events.clone(), stops.clone());
    let (_v, vcx) = cx.add_window_view(move |_, cx| Host {
        model: None,
        focus: cx.focus_handle(),
        events: e,
        sharing: true,
        stops: s,
    });
    vcx.run_until_parked();
    let b = vcx.debug_bounds("share-stop").expect("the pill's Stop");
    vcx.simulate_click(b.center(), Modifiers::none());
    vcx.run_until_parked();
    assert_eq!(*stops.borrow(), 1, "Stop stops the share");
}

/// PAR-050: a long source name widens Share; the permission note keeps a
/// readable width (not one letter per line) and the sources stay visible.
#[gpui::test]
fn a_long_source_name_does_not_squeeze_the_permission_note(cx: &mut TestAppContext) {
    cx.update(|cx| {
        themes::init_default(cx);
        components::init(cx);
    });
    let mut m = SharePickerModel::loading();
    m.set_sources(
        vec![display(1, true)],
        vec![window(
            7,
            "Visual Studio Code",
            "share_picker.rs — parla — a very long window title that keeps going and going",
        )],
    );
    m.apply(P::Tab(ShareTab::Window));
    let (_v, vcx) = cx.add_window_view(move |_, cx| Host {
        model: Some(m),
        focus: cx.focus_handle(),
        events: Rc::new(RefCell::new(Vec::new())),
        sharing: false,
        stops: Rc::new(RefCell::new(0)),
    });
    vcx.run_until_parked();
    let picker = vcx.debug_bounds("share-picker").expect("the picker");
    let note = vcx.debug_bounds("share-permission").expect("the note");
    let start = vcx.debug_bounds("share-start").expect("Share");
    let source = vcx.debug_bounds("share-window-0").expect("the window card");
    assert!(
        note.size.width >= themes::metrics::SPACE_12 * 2.0,
        "the note keeps a readable width: {:?}",
        note.size
    );
    assert!(
        note.size.height <= themes::metrics::SPACE_12 * 2.0,
        "the note is a few lines, not a column of letters: {:?}",
        note.size
    );
    assert!(
        start.right() <= picker.right(),
        "Share stays inside the panel"
    );
    assert!(
        source.size.height > themes::metrics::SPACE_8,
        "the window list stays visible: {:?}",
        source.size
    );
}

#[gpui::test]
fn the_region_tab_lists_the_displays_and_names_the_chosen_one(cx: &mut TestAppContext) {
    let mut m = listed();
    assert_eq!(m.region_display(), None, "not on the Region tab");
    m.apply(P::Select(ShareSource::Display(2)));
    assert!(m.apply(P::Tab(ShareTab::Region)));
    assert_eq!(
        m.selected,
        Some(ShareSource::Display(2)),
        "the chosen display carries over"
    );
    assert_eq!(m.region_display(), Some(2));
    assert!(m.apply(P::Select(ShareSource::Display(1))));
    assert_eq!(m.region_display(), Some(1));
    assert!(
        !m.apply(P::Select(ShareSource::Window(7))),
        "no windows here"
    );
    assert!(m.apply(P::Tab(ShareTab::Window)));
    assert_eq!(m.region_display(), None);
    assert!(m.apply(P::Tab(ShareTab::Region)));
    assert_eq!(m.region_display(), Some(1), "back to a display");

    let rect = components::ShareRect {
        x: 1,
        y: 2,
        width: 640,
        height: 360,
    };
    cx.update(|cx| {
        themes::init_default(cx);
        components::init(cx);
        assert_eq!(
            m.source_name(ShareSource::Region { display: 2, rect }, cx),
            "Region of Display 2"
        );
    });
}

#[gpui::test]
fn the_region_tab_draws_the_displays_and_select_region(cx: &mut TestAppContext) {
    cx.update(|cx| {
        themes::init_default(cx);
        components::init(cx);
    });
    let mut m = listed();
    m.apply(P::Tab(ShareTab::Region));
    let events = Rc::new(RefCell::new(Vec::new()));
    let e = events.clone();
    let (_v, vcx) = cx.add_window_view(move |_, cx| Host {
        model: Some(m),
        focus: cx.focus_handle(),
        events: e,
        sharing: false,
        stops: Rc::new(RefCell::new(0)),
    });
    vcx.run_until_parked();
    for id in [
        "share-tab-region",
        "share-display-0",
        "share-display-1",
        "share-start",
    ] {
        assert!(vcx.debug_bounds(id).is_some(), "{id} is drawn");
    }
    let b = vcx.debug_bounds("share-display-1").unwrap();
    vcx.simulate_click(b.center(), Modifiers::none());
    let b = vcx.debug_bounds("share-start").unwrap();
    vcx.simulate_click(b.center(), Modifiers::none());
    vcx.run_until_parked();
    assert_eq!(
        *events.borrow(),
        [P::Select(ShareSource::Display(2)), P::Share]
    );
}

#[gpui::test]
fn the_pill_offers_change_region_only_when_asked(cx: &mut TestAppContext) {
    cx.update(|cx| {
        themes::init_default(cx);
        components::init(cx);
    });
    let n = Rc::new(RefCell::new(0));
    let n2 = n.clone();
    let (_v, vcx) = cx.add_window_view(move |_, _| RegionPillHost { changes: n2 });
    vcx.run_until_parked();
    assert!(vcx.debug_bounds("share-stop").is_some());
    let b = vcx
        .debug_bounds("share-change-region")
        .expect("Change region");
    vcx.simulate_click(b.center(), Modifiers::none());
    vcx.run_until_parked();
    assert_eq!(*n.borrow(), 1);
}

struct RegionPillHost {
    changes: Rc<RefCell<usize>>,
}

impl Render for RegionPillHost {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let n = self.changes.clone();
        div().size_full().child(components::share_pill_region(
            "Region of Display 1",
            move |_, _| *n.borrow_mut() += 1,
            |_, _| {},
            cx,
        ))
    }
}
