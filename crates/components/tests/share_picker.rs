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
