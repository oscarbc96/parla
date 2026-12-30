//! App controls in a message: a press sends the control and its input.

use crate::common;

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;

use components::{
    ControlAction, ControlPress, RichColors, RichTextCx, TimelineSource, render_rich_text,
};
use domain::test_support::{member, mid, uid};
use domain::{
    Block, Capabilities, Control, ControlInput, ControlKind, ControlOption, ControlRef,
    Conversation, ConversationId, EmojiRef, Member, Message, MessageId, MessageWindow, RichText,
    UserId, WorkspaceState,
};
use gpui::{
    App, AppContext as _, Context, Focusable as _, InteractiveElement as _, IntoElement,
    ParentElement as _, Render, TestAppContext, Window, div,
};
use jiff::tz::TimeZone;
use settings::WorkspaceKey;

/// The control and input of a press that goes to the provider.
fn sent(p: &ControlPress) -> (&Arc<ControlRef>, &ControlInput) {
    match &p.action {
        ControlAction::Send { control, input } => (control, input),
        other => panic!("{other:?} is not sent"),
    }
}

struct Src {
    state: WorkspaceState,
    /// What every message's content parses to.
    content: Option<RichText>,
    presses: usize,
}

struct Parsed(RichText);

impl domain::ContentParser for Parsed {
    fn parse(&self, _: &Message) -> RichText {
        self.0.clone()
    }
}

impl TimelineSource for Src {
    fn window(&self, c: &ConversationId) -> Option<&MessageWindow> {
        self.state.windows.get(c)
    }
    fn member(&self, u: &UserId) -> Option<&Member> {
        self.state.members.get(u)
    }
    fn self_user(&self) -> Option<&UserId> {
        self.state.self_user.as_ref()
    }
    fn capabilities(&self) -> &Capabilities {
        &self.state.caps
    }
    fn load_older(&mut self, _: ConversationId, _: &mut App) {}
    fn edit(&mut self, _: MessageId, _: String, _: &mut App) {}
    fn delete(&mut self, _: MessageId, _: &mut App) {}
    fn react(&mut self, _: MessageId, _: EmojiRef, _: bool, _: &mut App) {}
    fn conversation(&self, id: &ConversationId) -> Option<&Conversation> {
        self.state.conversations.get(id)
    }
    fn custom_emoji(&self) -> Vec<domain::CustomEmoji> {
        Vec::new()
    }
    fn custom_emoji_image(&self, shortcode: &str) -> Option<domain::ImageRef> {
        ["bento", "roll"].contains(&shortcode).then(|| {
            domain::ImageRef::Web(format!("https://example.invalid/{shortcode}.png").into())
        })
    }
    fn content(&self) -> Arc<dyn domain::ContentParser> {
        match &self.content {
            Some(rt) => Arc::new(Parsed(rt.clone())),
            None => Arc::new(domain::PlainParser),
        }
    }
    fn interact(&mut self, input: domain::Input, _: &mut App) {
        if matches!(input, domain::Input::PressControl { .. }) {
            self.presses += 1;
        }
    }
}

fn src() -> Src {
    let mut state = WorkspaceState::new(WorkspaceKey::new("fake", "w1"), 1000);
    state.self_user = Some(uid("u1"));
    state.members.insert(uid("u1"), member("u1", "Alice"));
    Src {
        state,
        content: None,
        presses: 0,
    }
}

fn control_ref(action: &str) -> Arc<ControlRef> {
    Arc::new(ControlRef {
        action_id: action.into(),
        block_id: "b1".into(),
        payload: "{}".into(),
        container: "m".into(),
    })
}

fn button(label: &str, action: Option<Arc<ControlRef>>) -> Control {
    Control {
        action,
        ..Control::inert(label, ControlKind::Button)
    }
}

struct Host {
    src: Src,
    rt: RichText,
    enabled: bool,
    presses: Rc<RefCell<Vec<ControlPress>>>,
}

impl Render for Host {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let mut rcx = RichTextCx::new(
            &self.src,
            RichColors::default(),
            Arc::new(common::en()),
            TimeZone::UTC,
        );
        rcx.message = Some(mid("C1", "1000.000001"));
        rcx.controls_enabled = self.enabled;
        rcx.emoji = Some(&media::emoji_hook);
        let presses = self.presses.clone();
        rcx.on_control = Some(Rc::new(move |p, _, _| presses.borrow_mut().push(p)));
        let _ = cx;
        // As inside the timeline: its context, and an Enter bound to the
        // message's actions, which the timeline passes on while a control
        // inside it has the focus.
        div()
            .key_context("Timeline")
            .on_action(|_: &components::OpenActions, _, cx| cx.propagate())
            .child(render_rich_text(&self.rt, &rcx))
    }
}

fn host(
    cx: &mut TestAppContext,
    controls: Vec<Control>,
    enabled: bool,
) -> (Rc<RefCell<Vec<ControlPress>>>, &mut gpui::VisualTestContext) {
    host_blocks(cx, vec![Block::Actions(controls)], enabled)
}

fn host_blocks(
    cx: &mut TestAppContext,
    blocks: Vec<Block>,
    enabled: bool,
) -> (Rc<RefCell<Vec<ControlPress>>>, &mut gpui::VisualTestContext) {
    cx.update(|cx| {
        themes::init_default(cx);
        components::init(cx);
    });
    let presses = Rc::new(RefCell::new(Vec::new()));
    let p = presses.clone();
    let (_v, vcx) = cx.add_window_view(move |_, _| Host {
        src: src(),
        rt: RichText {
            blocks: Arc::from(blocks),
        },
        enabled,
        presses: p,
    });
    vcx.run_until_parked();
    draw(vcx);
    (presses, vcx)
}

fn draw(vcx: &mut gpui::VisualTestContext) {
    vcx.update(|window, cx| window.draw(cx).clear(cx));
}

fn click(vcx: &mut gpui::VisualTestContext, selector: &'static str) {
    let b = vcx
        .debug_bounds(selector)
        .unwrap_or_else(|| panic!("{selector} is drawn"));
    vcx.simulate_click(b.center(), gpui::Modifiers::none());
    vcx.run_until_parked();
    draw(vcx);
    draw(vcx);
}

#[gpui::test]
fn a_button_press_is_sent_with_the_control(cx: &mut TestAppContext) {
    let (presses, vcx) = host(
        cx,
        vec![button("Approve", Some(control_ref("approve")))],
        true,
    );
    click(vcx, "app-control-0");
    let got = presses.borrow();
    assert_eq!(got.len(), 1);
    assert_eq!(got[0].message, mid("C1", "1000.000001"));
    assert_eq!(&*sent(&got[0]).0.action_id, "approve");
    assert_eq!(*sent(&got[0]).1, ControlInput::Press);
}

#[gpui::test]
fn a_control_without_an_action_stays_disabled(cx: &mut TestAppContext) {
    let (presses, vcx) = host(cx, vec![button("Approve", None)], true);
    click(vcx, "app-control-0");
    assert!(presses.borrow().is_empty());
}

#[gpui::test]
fn controls_are_disabled_without_the_capability(cx: &mut TestAppContext) {
    let (presses, vcx) = host(cx, vec![button("Approve", Some(control_ref("a")))], false);
    click(vcx, "app-control-0");
    assert!(presses.borrow().is_empty());
}

#[gpui::test]
fn a_link_button_opens_its_address_and_sends_nothing(cx: &mut TestAppContext) {
    let link = Control {
        url: Some("https://example.test/menu".into()),
        ..button("Menu", None)
    };
    let (presses, vcx) = host(cx, vec![link], true);
    click(vcx, "app-control-0");
    assert_eq!(
        vcx.opened_url().as_deref(),
        Some("https://example.test/menu")
    );
    assert!(presses.borrow().is_empty());
}

/// A link button the app also hears about, as Block Kit's `url` buttons are.
fn app_link(url: &str) -> Control {
    Control {
        url: Some(url.into()),
        ..button("Menu", Some(control_ref("see")))
    }
}

const MENU: &str = "https://example.test/menu";

fn assert_one_press(presses: &Rc<RefCell<Vec<ControlPress>>>) {
    let got = presses.borrow();
    assert_eq!(got.len(), 1, "{got:?}");
    assert_eq!(&*sent(&got[0]).0.action_id, "see");
    assert_eq!(*sent(&got[0]).1, ControlInput::Press);
}

#[gpui::test]
fn a_link_button_opens_and_tells_the_app(cx: &mut TestAppContext) {
    let (presses, vcx) = host(cx, vec![app_link(MENU)], true);
    click(vcx, "app-control-0");
    assert_eq!(vcx.opened_url().as_deref(), Some(MENU));
    assert_one_press(&presses);
}

fn key_on_a_link_button(cx: &mut TestAppContext, key: &'static str) {
    let (presses, vcx) = host(cx, vec![app_link(MENU)], true);
    common::bind_shipped_enter(vcx);
    common::focus_named(vcx, |name| name == "Menu");
    vcx.simulate_keystrokes(key);
    draw(vcx);
    assert_eq!(vcx.opened_url().as_deref(), Some(MENU));
    assert_one_press(&presses);
}

#[gpui::test]
fn enter_on_a_link_button_opens_and_tells_the_app(cx: &mut TestAppContext) {
    key_on_a_link_button(cx, "enter");
}

#[gpui::test]
fn space_on_a_link_button_opens_and_tells_the_app(cx: &mut TestAppContext) {
    key_on_a_link_button(cx, "space");
}

#[gpui::test]
fn a_link_button_without_the_capability_only_opens(cx: &mut TestAppContext) {
    let (presses, vcx) = host(cx, vec![app_link(MENU)], false);
    click(vcx, "app-control-0");
    assert_eq!(vcx.opened_url().as_deref(), Some(MENU));
    assert!(presses.borrow().is_empty());
}

#[gpui::test]
fn a_refused_address_opens_nothing_and_the_app_still_hears(cx: &mut TestAppContext) {
    let (presses, vcx) = host(cx, vec![app_link("javascript:alert(1)")], true);
    click(vcx, "app-control-0");
    assert_eq!(vcx.opened_url(), None);
    assert_one_press(&presses);
}

/// Assistive technology presses a button that is named and offers a click.
#[gpui::test]
fn a_link_button_is_a_named_pressable_button(cx: &mut TestAppContext) {
    let (_, vcx) = host(cx, vec![app_link(MENU)], true);
    let buttons = common::a11y_buttons(vcx);
    assert!(buttons.contains(&("Menu".into(), true)), "{buttons:?}");
}

fn asking(control: Control) -> Control {
    Control {
        confirm: Some(Arc::new(domain::ControlConfirm::default())),
        ..control
    }
}

fn key_on_a_button_with_a_question(cx: &mut TestAppContext, key: &'static str) {
    let drop = asking(button("Drop", Some(control_ref("drop"))));
    let (presses, vcx) = host(cx, vec![drop], true);
    common::bind_shipped_enter(vcx);
    common::focus_named(vcx, |name| name == "Drop");
    vcx.simulate_keystrokes(key);
    draw(vcx);
    let got = presses.borrow();
    assert_eq!(got.len(), 1, "{got:?}");
    assert!(got[0].confirm.is_some(), "the question goes with it");
}

#[gpui::test]
fn enter_on_a_button_with_a_question_asks(cx: &mut TestAppContext) {
    key_on_a_button_with_a_question(cx, "enter");
}

#[gpui::test]
fn space_on_a_button_with_a_question_asks(cx: &mut TestAppContext) {
    key_on_a_button_with_a_question(cx, "space");
}

fn option(label: &str, value: &str) -> ControlOption {
    ControlOption {
        label: label.into(),
        value: value.into(),
    }
}

#[gpui::test]
fn choosing_a_select_option_sends_it(cx: &mut TestAppContext) {
    let select = Control {
        options: vec![option("Red", "r"), option("Blue", "b")],
        action: Some(control_ref("color")),
        ..Control::inert("Colour", ControlKind::Select)
    };
    let (presses, vcx) = host(cx, vec![select], true);
    click(vcx, "app-control-0");
    assert!(presses.borrow().is_empty(), "opening sends nothing");
    click(vcx, "app-control-option-1");
    let got = presses.borrow();
    assert_eq!(got.len(), 1);
    assert_eq!(*sent(&got[0]).1, ControlInput::Option(option("Blue", "b")));
}

#[gpui::test]
fn choosing_an_overflow_option_sends_it(cx: &mut TestAppContext) {
    let overflow = Control {
        options: vec![option("Edit", "e"), option("Delete", "d")],
        action: Some(control_ref("more")),
        ..Control::inert("More", ControlKind::Overflow)
    };
    let (presses, vcx) = host(cx, vec![overflow], true);
    click(vcx, "app-control-0");
    click(vcx, "app-control-option-0");
    assert_eq!(
        *sent(&presses.borrow()[0]).1,
        ControlInput::Option(option("Edit", "e"))
    );
}

#[gpui::test]
fn picking_a_day_sends_the_date(cx: &mut TestAppContext) {
    let date = Control {
        initial: Some("2026-05-01".into()),
        action: Some(control_ref("when")),
        ..Control::inert("Pick a date", ControlKind::DatePicker)
    };
    let (presses, vcx) = host(cx, vec![date], true);
    click(vcx, "app-control-0");
    click(vcx, "app-date-day-2026-05-03");
    assert_eq!(
        *sent(&presses.borrow()[0]).1,
        ControlInput::Date("2026-05-03".into())
    );
}

/// A select's popover keeps the timeline's Enter binding from its options.
#[gpui::test]
fn enter_on_a_select_option_picks_it_under_the_shipped_keymap(cx: &mut TestAppContext) {
    let select = Control {
        options: vec![option("Red", "r"), option("Blue", "b")],
        action: Some(control_ref("color")),
        ..Control::inert("Colour", ControlKind::Select)
    };
    let (presses, vcx) = host(cx, vec![select], true);
    common::bind_shipped_enter(vcx);
    click(vcx, "app-control-0");
    common::focus_named(vcx, |name| name == "Blue");
    vcx.simulate_keystrokes("enter");
    draw(vcx);
    assert_eq!(presses.borrow().len(), 1);
}

/// `control` with `:name:` in its labels noted as custom emoji; "soup" is one
/// the workspace has no picture of.
fn with_custom(control: Control) -> Control {
    Control {
        custom_emoji: ["bento", "roll", "soup"].map(Into::into).to_vec(),
        ..control
    }
}

fn has_button(vcx: &mut gpui::VisualTestContext, label: &str) -> bool {
    let nodes = common::a11y_nodes(vcx);
    common::has_node(&nodes, "Button", label)
}

#[gpui::test]
fn a_custom_emoji_in_a_button_is_drawn_and_named(cx: &mut TestAppContext) {
    let go = button("Lunch :bento: :soup:", Some(control_ref("go")));
    let (_, vcx) = host(cx, vec![with_custom(go)], true);
    assert!(vcx.debug_bounds("app-control-emoji-bento").is_some());
    assert!(vcx.debug_bounds("app-control-emoji-soup").is_none());
    assert!(has_button(vcx, "Lunch bento :soup:"));
}

#[gpui::test]
fn a_custom_emoji_in_a_disabled_button_is_drawn(cx: &mut TestAppContext) {
    let go = button("Lunch :bento:", None);
    let (_, vcx) = host(cx, vec![with_custom(go)], false);
    assert!(vcx.debug_bounds("app-control-emoji-bento").is_some());
}

#[gpui::test]
fn custom_emoji_show_in_a_select_and_the_choice_is_unchanged(cx: &mut TestAppContext) {
    let option = |label: &str, value: &str| ControlOption {
        label: label.into(),
        value: value.into(),
    };
    let select = with_custom(Control {
        options: vec![option("Tea :bento:", "a"), option("Rolls :roll:", "b")],
        initial: Some("a".into()),
        action: Some(control_ref("pick")),
        ..Control::inert("Pick", ControlKind::Select)
    });
    let (presses, vcx) = host(cx, vec![select], true);
    assert!(vcx.debug_bounds("app-control-emoji-bento").is_some());
    assert!(has_button(vcx, "Tea bento"));
    click(vcx, "app-control-0");
    assert!(vcx.debug_bounds("app-control-emoji-roll").is_some());
    assert_eq!(common::menu_item_names(vcx), ["Rolls roll", "Tea bento"]);
    click(vcx, "app-control-emoji-roll");
    let got = presses.borrow();
    assert_eq!(
        *sent(&got[0]).1,
        ControlInput::Option(option("Rolls :roll:", "b"))
    );
}

/// `control` as [`with_custom`], with the `literal` labels written with emoji
/// turned off.
fn with_literal(control: Control, literal: &[&str]) -> Control {
    Control {
        literal_texts: literal.iter().map(|t| Arc::from(*t)).collect(),
        ..with_custom(control)
    }
}

fn select(label: &str, options: &[&str]) -> Control {
    Control {
        options: options
            .iter()
            .map(|l| ControlOption {
                label: (*l).into(),
                value: (*l).into(),
            })
            .collect(),
        action: Some(control_ref("pick")),
        ..Control::inert(label, ControlKind::Select)
    }
}

#[gpui::test]
fn a_placeholder_with_emoji_off_stays_as_written_beside_an_option_that_shows_it(
    cx: &mut TestAppContext,
) {
    let c = with_literal(
        select(":bento: Size", &[":bento: Large"]),
        &[":bento: Size"],
    );
    let (_, vcx) = host(cx, vec![c], true);
    assert!(vcx.debug_bounds("app-control-emoji-bento").is_none());
    assert!(has_button(vcx, ":bento: Size"));
    click(vcx, "app-control-0");
    assert!(vcx.debug_bounds("app-control-emoji-bento").is_some());
    assert_eq!(common::menu_item_names(vcx), ["bento Large"]);
}

#[gpui::test]
fn each_option_keeps_its_own_emoji_setting(cx: &mut TestAppContext) {
    let c = with_literal(
        select("Pick", &[":bento: Off", ":bento: On", ":roll: Off"]),
        &[":bento: Off", ":roll: Off"],
    );
    let (_, vcx) = host(cx, vec![c], true);
    click(vcx, "app-control-0");
    assert!(vcx.debug_bounds("app-control-emoji-bento").is_some());
    assert!(vcx.debug_bounds("app-control-emoji-roll").is_none());
    assert_eq!(
        common::menu_item_names(vcx),
        [":bento: Off", ":roll: Off", "bento On"]
    );
}

#[gpui::test]
fn a_disabled_control_with_emoji_off_draws_no_picture(cx: &mut TestAppContext) {
    let c = with_literal(button("Lunch :bento:", None), &["Lunch :bento:"]);
    let (_, vcx) = host(cx, vec![c], false);
    assert!(vcx.debug_bounds("app-control-emoji-bento").is_none());
}

#[gpui::test]
fn enter_on_an_app_button_in_the_timeline_presses_it_once(cx: &mut TestAppContext) {
    cx.update(|cx| {
        themes::init_default(cx);
        components::init(cx);
    });
    let mut source = src();
    source.state.caps.interactive_controls = true;
    source.content = Some(RichText {
        blocks: Arc::from(vec![Block::Actions(vec![button(
            "Approve",
            Some(control_ref("approve")),
        )])]),
    });
    let m = domain::test_support::msg("C1", "1000.000001", "request");
    let id = m.id.clone();
    domain::reduce(
        &mut source.state,
        domain::Input::HistoryLoaded {
            conversation: id.conversation.clone(),
            page: domain::HistoryPage {
                messages: vec![m],
                has_more: false,
                thread_read: None,
            },
        },
    );
    let source = cx.new(|_| source);
    let shown = source.clone();
    let (view, vcx) = cx.add_window_view(move |_, cx| {
        components::Timeline::new(shown, id.conversation.clone(), settings::Clock::H24, cx)
    });
    vcx.run_until_parked();
    common::bind_shipped_enter(vcx);
    vcx.update(|w, cx| w.focus(&view.read(cx).focus_handle(cx), cx));
    view.update(vcx, |t, cx| t.select(Some(mid("C1", "1000.000001")), cx));
    draw(vcx);
    common::focus_named(vcx, |name| name == "Approve");
    common::press_enter(vcx);
    assert_eq!(source.read_with(vcx, |s, _| s.presses), 1);
    assert_eq!(view.read_with(vcx, |v, _| v.menu_open_for().cloned()), None);
}

/// A table with each of `controls` in a row of its own, beside its name.
fn table(controls: Vec<Control>) -> Vec<Block> {
    let text = |s: &str| {
        vec![domain::Inline::Text {
            text: s.into(),
            style: Default::default(),
        }]
    };
    vec![Block::Table {
        header: false,
        rows: controls
            .iter()
            .map(|c| vec![text("Fern"), text(&c.label)])
            .collect(),
        controls: controls
            .into_iter()
            .enumerate()
            .map(|(row, control)| domain::CellControl {
                row,
                cell: 1,
                control,
            })
            .collect(),
    }]
}

#[gpui::test]
fn a_cell_button_press_is_sent_with_the_control(cx: &mut TestAppContext) {
    let blocks = table(vec![
        button("Water", Some(control_ref("water"))),
        button("Prune", Some(control_ref("prune"))),
    ]);
    let (presses, vcx) = host_blocks(cx, blocks, true);
    click(vcx, "app-control-1");
    let got = presses.borrow();
    assert_eq!(got.len(), 1, "{got:?}");
    assert_eq!(&*sent(&got[0]).0.action_id, "prune");
    assert_eq!(*sent(&got[0]).1, ControlInput::Press);
}

#[gpui::test]
fn a_cell_button_with_a_question_takes_it_along(cx: &mut TestAppContext) {
    let drop = asking(button("Drop", Some(control_ref("drop"))));
    let (presses, vcx) = host_blocks(cx, table(vec![drop]), true);
    click(vcx, "app-control-0");
    assert!(presses.borrow()[0].confirm.is_some());
}

#[gpui::test]
fn a_cell_link_button_opens_and_tells_the_app(cx: &mut TestAppContext) {
    let (presses, vcx) = host_blocks(cx, table(vec![app_link(MENU)]), true);
    click(vcx, "app-control-0");
    assert_eq!(vcx.opened_url().as_deref(), Some(MENU));
    assert_one_press(&presses);
}

#[gpui::test]
fn a_cell_button_is_disabled_without_the_capability(cx: &mut TestAppContext) {
    let drop = button("Drop", Some(control_ref("drop")));
    let (presses, vcx) = host_blocks(cx, table(vec![drop]), false);
    click(vcx, "app-control-0");
    assert!(presses.borrow().is_empty());
}

fn key_on_a_cell_button(cx: &mut TestAppContext, key: &'static str) {
    let water = button("Water", Some(control_ref("water")));
    let (presses, vcx) = host_blocks(cx, table(vec![water]), true);
    common::bind_shipped_enter(vcx);
    common::focus_named(vcx, |name| name == "Water");
    vcx.simulate_keystrokes(key);
    draw(vcx);
    assert_eq!(presses.borrow().len(), 1, "{:?}", presses.borrow());
}

#[gpui::test]
fn enter_presses_a_cell_button_once(cx: &mut TestAppContext) {
    key_on_a_cell_button(cx, "enter");
}

#[gpui::test]
fn space_presses_a_cell_button_once(cx: &mut TestAppContext) {
    key_on_a_cell_button(cx, "space");
}

#[gpui::test]
fn a_cell_button_draws_its_custom_emoji(cx: &mut TestAppContext) {
    let lunch = Control {
        custom_emoji: vec!["bento".into()],
        url: Some(MENU.into()),
        ..button(":bento: Lunch", None)
    };
    let (_, vcx) = host_blocks(cx, table(vec![lunch]), true);
    assert!(vcx.debug_bounds("app-control-emoji-bento").is_some());
}
