//! PAR-051: the share picker in a short call window keeps its sources
//! visible: the cards to pick a screen or a window never shrink to nothing.

use components::{
    ShareDisplay, SharePickerEvent as P, SharePickerModel, ShareTab, ShareWindow, share_picker,
};
use gpui::{
    Context, FocusHandle, IntoElement, ParentElement as _, Render, Styled as _, TestAppContext,
    Window, div,
};
use themes::metrics;

struct Short {
    model: SharePickerModel,
    focus: FocusHandle,
}

impl Render for Short {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // The call window's body at its minimum size.
        div()
            .relative()
            .w(metrics::LAYOUT_CALL_WINDOW_MIN_WIDTH)
            .h(metrics::LAYOUT_CALL_WINDOW_MIN_HEIGHT)
            .child(share_picker(&self.model, &self.focus, |_, _, _| {}, cx))
    }
}

fn model(tab: ShareTab) -> SharePickerModel {
    let mut m = SharePickerModel::loading();
    m.set_sources(
        vec![
            ShareDisplay {
                id: 1,
                width: 3024,
                height: 1964,
                main: true,
            },
            ShareDisplay {
                id: 2,
                width: 2560,
                height: 1440,
                main: false,
            },
        ],
        // Short names: a long one squeezing the footer is PAR-050's.
        (1..=9)
            .map(|id| ShareWindow {
                id,
                app: format!("App {id}").into(),
                title: "".into(),
            })
            .collect(),
    );
    m.apply(P::Tab(tab));
    m
}

fn assert_sources_visible(cx: &mut TestAppContext, tab: ShareTab, card: &'static str) {
    let (_v, vcx) = cx.add_window_view(move |_, cx| Short {
        model: model(tab),
        focus: cx.focus_handle(),
    });
    vcx.run_until_parked();
    let sources = vcx.debug_bounds("share-sources").expect("the sources area");
    let first = vcx.debug_bounds(card).expect("the first card");
    assert!(
        sources.size.height >= metrics::SPACE_12,
        "{tab:?}: the sources keep a visible height: {:?}",
        sources.size
    );
    assert!(
        first.top() >= sources.top() && first.top() + metrics::SPACE_10 <= sources.bottom(),
        "{tab:?}: the first card shows inside the sources ({first:?} in {sources:?})"
    );
    let picker = vcx.debug_bounds("share-picker").expect("the panel");
    let start = vcx.debug_bounds("share-start").expect("Share");
    assert!(
        start.bottom() <= picker.bottom(),
        "{tab:?}: Share stays inside the panel ({start:?} in {picker:?})"
    );
}

#[gpui::test]
fn a_short_window_keeps_the_screen_cards_visible(cx: &mut TestAppContext) {
    cx.update(|cx| {
        themes::init_default(cx);
        components::init(cx);
    });
    assert_sources_visible(cx, ShareTab::Screen, "share-display-0");
}

#[gpui::test]
fn a_short_window_keeps_the_window_cards_visible(cx: &mut TestAppContext) {
    cx.update(|cx| {
        themes::init_default(cx);
        components::init(cx);
    });
    assert_sources_visible(cx, ShareTab::Window, "share-window-0");
}
