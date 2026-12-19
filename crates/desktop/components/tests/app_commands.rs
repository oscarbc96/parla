//! App commands in the composer: listed in the slash menu, run through the
//! source, and their failures kept as notices.

use std::cell::RefCell;
use std::rc::Rc;

use components::slash_menu::{self, SlashSource};
use components::{Composer, ComposerSource, Send};
use domain::test_support::{cid, uid};
use domain::{
    AppCommand, AppCommandError, Capabilities, ConversationId, MessageTs, MessageWindow, UserId,
};
use gpui::{AppContext as _, Entity, Focusable as _, TestAppContext, VisualTestContext};
use i18n::Translate as _;

type Ran = Rc<RefCell<Vec<(ConversationId, Option<MessageTs>, String, String)>>>;

struct Src {
    me: UserId,
    caps: Capabilities,
    commands: Vec<AppCommand>,
    result: Result<(), AppCommandError>,
    ran: Ran,
}

impl ComposerSource for Src {
    fn window(&self, _: &ConversationId) -> Option<&MessageWindow> {
        None
    }
    fn self_user(&self) -> Option<&UserId> {
        Some(&self.me)
    }
    fn capabilities(&self) -> &Capabilities {
        &self.caps
    }
    fn app_commands(&self) -> &[AppCommand] {
        &self.commands
    }
    fn run_app_command(
        &mut self,
        c: ConversationId,
        thread: Option<MessageTs>,
        cmd: AppCommand,
        text: String,
        _: &mut gpui::App,
    ) -> gpui::Task<Result<(), AppCommandError>> {
        self.ran.borrow_mut().push((c, thread, cmd.key, text));
        gpui::Task::ready(self.result.clone())
    }
}

fn poll() -> AppCommand {
    AppCommand {
        name: "poll".into(),
        description: "Create a poll".into(),
        usage: "[question]".into(),
        app: "Polls".into(),
        key: "A1".into(),
    }
}

fn setup(
    cx: &mut TestAppContext,
    commands: Vec<AppCommand>,
    result: Result<(), AppCommandError>,
) -> (Entity<Composer<Src>>, Ran, &mut VisualTestContext) {
    cx.update(|cx| {
        themes::init_default(cx);
        components::init(cx);
    });
    let ran = Ran::default();
    let r = ran.clone();
    let src = cx.new(move |_| Src {
        me: uid("u0"),
        caps: Capabilities::default(),
        commands,
        result,
        ran: r,
    });
    let (view, vcx) = cx.add_window_view(move |_w, cx| Composer::new(src, cid("C1"), cx));
    vcx.update(|w, cx| {
        let h = view.read(cx).focus_handle(cx);
        w.focus(&h, cx);
    });
    (view, ran, vcx)
}

fn text(v: &Entity<Composer<Src>>, vcx: &mut VisualTestContext) -> String {
    v.read_with(vcx, |c, cx| c.text(cx).to_string())
}

fn notice(v: &Entity<Composer<Src>>, vcx: &mut VisualTestContext) -> Option<String> {
    vcx.update(|_, cx| v.read(cx).slash_notice(cx.localizer()))
}

#[gpui::test]
fn the_menu_lists_app_commands_after_the_built_ins_with_their_hint(cx: &mut TestAppContext) {
    let (v, _ran, vcx) = setup(
        cx,
        vec![
            poll(),
            AppCommand {
                name: "remind".into(),
                ..poll()
            },
        ],
        Ok(()),
    );
    vcx.simulate_input("/");
    let rows = v.read_with(vcx, |c, _| {
        c.slash_items()
            .unwrap()
            .iter()
            .map(|e| (e.name.to_string(), e.source.clone(), e.hint.clone()))
            .collect::<Vec<_>>()
    });
    // `/remind` is not offered (it needs the capability) and the app's one of
    // that name stays out: a built-in name is never shadowed.
    assert_eq!(
        rows.last().unwrap(),
        &(
            "poll".to_string(),
            SlashSource::Workspace,
            Some("[question]".into())
        )
    );
    assert!(rows.iter().all(|(n, ..)| n != "remind"));
    vcx.run_until_parked();
    assert_eq!(
        rows.len(),
        6,
        "mute, msg, shrug, collapse, expand and the app command"
    );
    assert!(
        vcx.debug_bounds("slash-hint-5").is_some(),
        "the hint is drawn"
    );
}

#[gpui::test]
fn the_usage_line_joins_the_name_and_the_hint(_cx: &mut TestAppContext) {
    assert_eq!(slash_menu::app_usage(&poll()), "/poll [question]");
    let bare = AppCommand {
        usage: String::new(),
        ..poll()
    };
    assert_eq!(slash_menu::app_usage(&bare), "/poll");
}

#[gpui::test]
fn an_app_command_runs_with_the_rest_of_the_line_and_clears_the_input(cx: &mut TestAppContext) {
    let (v, ran, vcx) = setup(cx, vec![poll()], Ok(()));
    vcx.simulate_input("/poll lunch? \"a\" \"b\"");
    vcx.dispatch_action(Send);
    vcx.run_until_parked();
    assert_eq!(
        ran.borrow().as_slice(),
        [(
            cid("C1"),
            None,
            "A1".to_string(),
            "lunch? \"a\" \"b\"".to_string()
        )]
    );
    assert_eq!(text(&v, vcx), "");
    assert_eq!(notice(&v, vcx), None);
}

#[gpui::test]
fn no_answer_keeps_the_input_and_says_so(cx: &mut TestAppContext) {
    let (v, _ran, vcx) = setup(cx, vec![poll()], Err(AppCommandError::NoAnswer));
    vcx.simulate_input("/poll hi");
    vcx.dispatch_action(Send);
    vcx.run_until_parked();
    assert_eq!(text(&v, vcx), "/poll hi");
    assert_eq!(
        notice(&v, vcx).as_deref(),
        Some("/poll did not answer. Try again.")
    );
}

#[gpui::test]
fn a_command_without_a_thread_form_says_so(cx: &mut TestAppContext) {
    let (v, _ran, vcx) = setup(cx, vec![poll()], Err(AppCommandError::NotInThreads));
    vcx.simulate_input("/poll hi");
    vcx.dispatch_action(Send);
    vcx.run_until_parked();
    assert_eq!(text(&v, vcx), "/poll hi");
    assert_eq!(
        notice(&v, vcx).as_deref(),
        Some("/poll does not work in a thread")
    );
}

#[gpui::test]
fn an_unknown_command_and_a_provider_error_keep_the_input(cx: &mut TestAppContext) {
    let (v, _ran, vcx) = setup(cx, vec![poll()], Err(AppCommandError::Unknown));
    vcx.simulate_input("/poll hi");
    vcx.dispatch_action(Send);
    vcx.run_until_parked();
    assert_eq!(
        notice(&v, vcx).as_deref(),
        Some("/poll is not supported in Parla")
    );
    let (v, _ran, vcx) = setup(
        cx,
        vec![poll()],
        Err(AppCommandError::Provider(domain::ProviderError::Network(
            "down".into(),
        ))),
    );
    vcx.simulate_input("/poll hi");
    vcx.dispatch_action(Send);
    vcx.run_until_parked();
    assert_eq!(text(&v, vcx), "/poll hi");
    assert!(
        notice(&v, vcx)
            .unwrap()
            .starts_with("/poll failed: network error")
    );
}

#[gpui::test]
fn a_name_that_is_no_app_command_stays_unsupported(cx: &mut TestAppContext) {
    let (v, ran, vcx) = setup(cx, vec![poll()], Ok(()));
    vcx.simulate_input("/giphy cats");
    vcx.dispatch_action(Send);
    vcx.run_until_parked();
    assert!(ran.borrow().is_empty());
    assert_eq!(
        notice(&v, vcx).as_deref(),
        Some("/giphy is not supported in Parla")
    );
}
