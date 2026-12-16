//! A plugin's slash command run from the composer: `/name args` on the first
//! line, the text below it as the plugin's draft, the draft it returns, the
//! failure notice and the note above the composer.

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;

use client_plugin_view::{
    ButtonBlock, ButtonLook, Node, NodeKind, Span, ViewEvent, ViewId, ViewTree,
};
use components::plugin_slash::{NoteOp, PluginNote, PluginNotes, PluginSlashDone, PluginSlashRun};
use components::plugin_view::LinkGate;
use components::slash_menu::{PluginSlash, PluginSlashCommands};
use components::{Composer, ComposerEvent, ComposerSource, Send};
use domain::test_support::{cid, uid};
use domain::{
    AppCommand, AppCommandError, Capabilities, ConversationId, MessageTs, MessageWindow, UserId,
};
use gpui::{AppContext as _, Entity, Focusable as _, Task, TestAppContext, VisualTestContext};
use i18n::Translate as _;

type Runs = Rc<RefCell<Vec<PluginSlashRun>>>;
type Events = Rc<RefCell<Vec<ComposerEvent>>>;
type Sent = Rc<RefCell<Vec<(ViewId, ViewEvent)>>>;
type Answer = Result<PluginSlashDone, String>;
type AppRan = Rc<RefCell<Vec<String>>>;

struct Src {
    me: UserId,
    caps: Capabilities,
    runs: Runs,
    sent: Sent,
    app: Vec<AppCommand>,
    app_ran: AppRan,
    /// Answers handed out one per run; a receiver stays pending until sent.
    answers: Vec<futures::channel::oneshot::Receiver<Answer>>,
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
        &self.app
    }
    fn run_app_command(
        &mut self,
        _: ConversationId,
        _: Option<MessageTs>,
        cmd: AppCommand,
        _: String,
        _: &mut gpui::App,
    ) -> Task<Result<(), AppCommandError>> {
        self.app_ran.borrow_mut().push(cmd.key);
        Task::ready(Ok(()))
    }
    fn run_plugin_slash(
        &mut self,
        run: PluginSlashRun,
        cx: &mut gpui::App,
    ) -> Option<Task<Answer>> {
        self.runs.borrow_mut().push(run);
        if self.answers.is_empty() {
            return None;
        }
        let rx = self.answers.remove(0);
        Some(cx.spawn(async move |_| rx.await.unwrap_or(Err("gone".into()))))
    }
    fn plugin_note_event(&mut self, view: &ViewId, event: ViewEvent, _: &mut gpui::App) {
        self.sent.borrow_mut().push((view.clone(), event));
    }
}

struct Rig {
    view: Entity<Composer<Src>>,
    runs: Runs,
    sent: Sent,
    app_ran: AppRan,
    events: Events,
    answers: Vec<futures::channel::oneshot::Sender<Answer>>,
}

fn setup(cx: &mut TestAppContext, answers: usize) -> (Rig, &mut VisualTestContext) {
    setup_with(cx, answers, Vec::new())
}

fn setup_with(
    cx: &mut TestAppContext,
    answers: usize,
    app: Vec<AppCommand>,
) -> (Rig, &mut VisualTestContext) {
    cx.update(|cx| {
        themes::init_default(cx);
        components::init(cx);
        cx.set_global(PluginSlashCommands(
            vec![
                PluginSlash {
                    name: "plug".into(),
                    description: "A plugin command".into(),
                    plugin: "Plugger".into(),
                },
                PluginSlash {
                    name: "remind".into(),
                    description: "Shadows a built-in".into(),
                    plugin: "Plugger".into(),
                },
            ]
            .into(),
        ));
    });
    let (runs, sent, app_ran) = (Runs::default(), Sent::default(), AppRan::default());
    let (txs, rxs): (Vec<_>, Vec<_>) = (0..answers)
        .map(|_| futures::channel::oneshot::channel::<Answer>())
        .unzip();
    let (r, s, a) = (runs.clone(), sent.clone(), app_ran.clone());
    let src = cx.new(move |_| Src {
        me: uid("u0"),
        caps: Capabilities::default(),
        runs: r,
        sent: s,
        app,
        app_ran: a,
        answers: rxs,
    });
    let (view, vcx) = cx.add_window_view(move |_w, cx| Composer::new(src, cid("C1"), cx));
    let events: Events = Rc::default();
    let sink = events.clone();
    vcx.update(|w, cx| {
        cx.subscribe(&view, move |_, e: &ComposerEvent, _| {
            sink.borrow_mut().push(e.clone())
        })
        .detach();
        let h = view.read(cx).focus_handle(cx);
        w.focus(&h, cx);
    });
    (
        Rig {
            view,
            runs,
            sent,
            app_ran,
            events,
            answers: txs,
        },
        vcx,
    )
}

fn set(rig: &Rig, vcx: &mut VisualTestContext, text: &str) {
    rig.view
        .update(vcx, |c, cx| c.set_text(text.to_owned(), cx));
}

fn text(rig: &Rig, vcx: &mut VisualTestContext) -> String {
    rig.view.read_with(vcx, |c, cx| c.text(cx).to_string())
}

fn notice(rig: &Rig, vcx: &mut VisualTestContext) -> Option<String> {
    vcx.update(|_, cx| rig.view.read(cx).slash_notice(cx.localizer()))
}

fn enter(vcx: &mut VisualTestContext) {
    vcx.dispatch_action(Send);
    vcx.run_until_parked();
}

fn done(draft: &str, note: Option<PluginNote>) -> Answer {
    Ok(PluginSlashDone {
        draft: draft.to_owned(),
        note,
    })
}

fn note() -> PluginNote {
    let node = |parent, kind| Node {
        id: None,
        parent,
        kind,
    };
    PluginNote {
        view: "plug:1".into(),
        tree: Arc::new(ViewTree {
            nodes: vec![
                node(None, NodeKind::Column),
                node(
                    Some(0),
                    NodeKind::Text(vec![Span {
                        text: "Only you see this".into(),
                        bold: false,
                        italic: false,
                        code: false,
                        link: None,
                    }]),
                ),
                Node {
                    id: Some("go".into()),
                    parent: Some(0),
                    kind: NodeKind::Button(ButtonBlock {
                        label: "Go".into(),
                        look: ButtonLook::Default,
                        disabled: false,
                    }),
                },
            ],
            header: None,
        }),
        links: LinkGate::deny_all(),
    }
}

fn click(vcx: &mut VisualTestContext, selector: &'static str) {
    vcx.run_until_parked();
    let b = vcx
        .debug_bounds(selector)
        .unwrap_or_else(|| panic!("{selector} is drawn"));
    vcx.simulate_click(b.center(), gpui::Modifiers::default());
    vcx.run_until_parked();
}

#[gpui::test]
fn enter_runs_the_command_with_args_and_the_draft_below(cx: &mut TestAppContext) {
    let (mut rig, vcx) = setup(cx, 1);
    set(&rig, vcx, "/plug  some args \nline two");
    enter(vcx);
    {
        let runs = rig.runs.borrow();
        assert_eq!(runs.len(), 1);
        assert_eq!(runs[0].command, "plug");
        assert_eq!(runs[0].args, "some args");
        assert_eq!(runs[0].draft, "line two");
        assert_eq!(runs[0].cursor, "line two".len());
        assert_eq!(runs[0].conversation, cid("C1"));
    }
    // It runs: the text stays until the answer, and nothing was sent.
    assert_eq!(text(&rig, vcx), "/plug  some args \nline two");
    rig.answers
        .remove(0)
        .send(done("rewritten", None))
        .expect("pending");
    vcx.run_until_parked();
    assert_eq!(text(&rig, vcx), "rewritten");
    assert!(notice(&rig, vcx).is_none());
    assert!(
        !rig.events
            .borrow()
            .iter()
            .any(|e| matches!(e, ComposerEvent::Submit { .. }))
    );
}

#[gpui::test]
fn an_empty_draft_empties_the_composer(cx: &mut TestAppContext) {
    let (mut rig, vcx) = setup(cx, 1);
    set(&rig, vcx, "/plug");
    enter(vcx);
    rig.answers.remove(0).send(done("", None)).expect("pending");
    vcx.run_until_parked();
    assert_eq!(text(&rig, vcx), "");
}

#[gpui::test]
fn text_typed_meanwhile_is_kept(cx: &mut TestAppContext) {
    let (mut rig, vcx) = setup(cx, 1);
    set(&rig, vcx, "/plug\nabc");
    enter(vcx);
    set(&rig, vcx, "/plug\nabc and more");
    rig.answers
        .remove(0)
        .send(done("x", None))
        .expect("pending");
    vcx.run_until_parked();
    assert_eq!(text(&rig, vcx), "/plug\nabc and more");
}

#[gpui::test]
fn a_failure_keeps_the_text_and_says_why(cx: &mut TestAppContext) {
    let (mut rig, vcx) = setup(cx, 1);
    set(&rig, vcx, "/plug boom");
    enter(vcx);
    rig.answers
        .remove(0)
        .send(Err("it broke".into()))
        .expect("pending");
    vcx.run_until_parked();
    assert_eq!(text(&rig, vcx), "/plug boom");
    let n = notice(&rig, vcx).expect("a notice");
    assert!(
        n.contains("Plugger") && n.contains("/plug") && n.contains("it broke"),
        "{n}"
    );
}

#[gpui::test]
fn a_built_in_name_is_not_routed_to_plugins(cx: &mut TestAppContext) {
    let (rig, vcx) = setup(cx, 1);
    set(&rig, vcx, "/remind");
    enter(vcx);
    assert!(rig.runs.borrow().is_empty());
}

#[gpui::test]
fn an_unknown_name_is_not_routed_to_plugins(cx: &mut TestAppContext) {
    let (rig, vcx) = setup(cx, 1);
    set(&rig, vcx, "/nothing here");
    enter(vcx);
    assert!(rig.runs.borrow().is_empty());
    assert!(notice(&rig, vcx).is_some());
}

#[gpui::test]
fn a_second_enter_while_running_is_ignored(cx: &mut TestAppContext) {
    let (mut rig, vcx) = setup(cx, 2);
    set(&rig, vcx, "/plug x");
    enter(vcx);
    enter(vcx);
    assert_eq!(rig.runs.borrow().len(), 1);
    rig.answers.remove(0).send(done("", None)).expect("pending");
    vcx.run_until_parked();
    set(&rig, vcx, "/plug y");
    enter(vcx);
    assert_eq!(rig.runs.borrow().len(), 2);
}

#[gpui::test]
fn args_over_the_limit_do_not_call_the_plugin(cx: &mut TestAppContext) {
    let (rig, vcx) = setup(cx, 1);
    set(&rig, vcx, &format!("/plug {}", "a".repeat(4097)));
    enter(vcx);
    assert!(rig.runs.borrow().is_empty());
    assert!(notice(&rig, vcx).is_some());
}

#[gpui::test]
fn the_note_shows_above_the_composer_and_a_click_dismisses_it(cx: &mut TestAppContext) {
    let (mut rig, vcx) = setup(cx, 1);
    set(&rig, vcx, "/plug");
    enter(vcx);
    rig.answers
        .remove(0)
        .send(done("", Some(note())))
        .expect("pending");
    vcx.run_until_parked();
    assert!(vcx.debug_bounds("composer-plugin-note").is_some());
    // What the user does in the note goes to the plugin.
    click(vcx, "pv-go");
    assert_eq!(
        rig.sent.borrow().as_slice(),
        [("plug:1".to_owned(), ViewEvent::Click("go".into()))]
    );
    click(vcx, "composer-plugin-note-dismiss");
    assert!(vcx.debug_bounds("composer-plugin-note").is_none());
    assert_eq!(
        rig.sent.borrow().last(),
        Some(&("plug:1".to_owned(), ViewEvent::Closed))
    );
}

#[gpui::test]
fn switching_conversation_drops_the_note(cx: &mut TestAppContext) {
    let (mut rig, vcx) = setup(cx, 1);
    set(&rig, vcx, "/plug");
    enter(vcx);
    rig.answers
        .remove(0)
        .send(done("", Some(note())))
        .expect("pending");
    vcx.run_until_parked();
    assert!(vcx.debug_bounds("composer-plugin-note").is_some());
    rig.view
        .update(vcx, |c, cx| c.set_conversation(cid("C2"), cx));
    vcx.run_until_parked();
    assert!(vcx.debug_bounds("composer-plugin-note").is_none());
    assert_eq!(
        rig.sent.borrow().last(),
        Some(&("plug:1".to_owned(), ViewEvent::Closed))
    );
}

#[gpui::test]
fn a_new_note_replaces_the_old_one(cx: &mut TestAppContext) {
    let (mut rig, vcx) = setup(cx, 2);
    for _ in 0..2 {
        set(&rig, vcx, "/plug");
        enter(vcx);
        rig.answers
            .remove(0)
            .send(done("", Some(note())))
            .expect("pending");
        vcx.run_until_parked();
    }
    // The first note's view was closed when the second replaced it.
    assert_eq!(rig.sent.borrow().len(), 1);
    assert!(vcx.debug_bounds("composer-plugin-note").is_some());
}

/// The note of `note()` with its button called `again`.
fn renamed_tree() -> ViewTree {
    let mut tree = (*note().tree).clone();
    tree.nodes[2].id = Some("again".into());
    tree
}

#[gpui::test]
fn a_ui_update_on_the_notes_view_replaces_its_tree(cx: &mut TestAppContext) {
    let (mut rig, vcx) = setup(cx, 1);
    set(&rig, vcx, "/plug");
    enter(vcx);
    rig.answers
        .remove(0)
        .send(done("", Some(note())))
        .expect("pending");
    vcx.run_until_parked();
    vcx.run_until_parked();
    assert!(vcx.debug_bounds("pv-go").is_some());
    let view: ViewId = "plug:1".into();
    let applied = vcx.update(|_, cx| {
        assert!(PluginNotes::has(&view, cx));
        PluginNotes::apply(&view, NoteOp::Replace(renamed_tree()), cx)
    });
    assert!(applied);
    vcx.run_until_parked();
    assert!(vcx.debug_bounds("pv-go").is_none());
    assert!(vcx.debug_bounds("pv-again").is_some());
}

#[gpui::test]
fn a_ui_close_on_the_notes_view_removes_it_without_telling_the_plugin(cx: &mut TestAppContext) {
    let (mut rig, vcx) = setup(cx, 1);
    set(&rig, vcx, "/plug");
    enter(vcx);
    rig.answers
        .remove(0)
        .send(done("", Some(note())))
        .expect("pending");
    vcx.run_until_parked();
    assert!(vcx.debug_bounds("composer-plugin-note").is_some());
    let view: ViewId = "plug:1".into();
    assert!(vcx.update(|_, cx| PluginNotes::apply(&view, NoteOp::Close, cx)));
    vcx.run_until_parked();
    assert!(vcx.debug_bounds("composer-plugin-note").is_none());
    assert!(rig.sent.borrow().is_empty());
    // Gone from the registry: a later call is not a note's.
    assert!(vcx.update(|_, cx| !PluginNotes::has(&view, cx)));
}

#[gpui::test]
fn dismissing_the_note_unregisters_it(cx: &mut TestAppContext) {
    let (mut rig, vcx) = setup(cx, 1);
    set(&rig, vcx, "/plug");
    enter(vcx);
    rig.answers
        .remove(0)
        .send(done("", Some(note())))
        .expect("pending");
    vcx.run_until_parked();
    click(vcx, "composer-plugin-note-dismiss");
    let view: ViewId = "plug:1".into();
    assert!(vcx.update(|_, cx| !PluginNotes::has(&view, cx)));
}

fn app_plug() -> AppCommand {
    AppCommand {
        name: "plug".into(),
        description: "An app command".into(),
        usage: String::new(),
        app: "Apps".into(),
        key: "A1".into(),
    }
}

#[gpui::test]
fn an_app_command_runs_before_a_plugin_command_of_the_same_name(cx: &mut TestAppContext) {
    let (rig, vcx) = setup_with(cx, 1, vec![app_plug()]);
    set(&rig, vcx, "/plug x");
    enter(vcx);
    assert_eq!(rig.app_ran.borrow().as_slice(), ["A1".to_owned()]);
    assert!(rig.runs.borrow().is_empty());
}

#[gpui::test]
fn the_menu_lists_the_app_command_not_the_plugin_one_of_the_same_name(cx: &mut TestAppContext) {
    cx.update(|cx| {
        themes::init_default(cx);
        components::init(cx);
        cx.set_global(PluginSlashCommands(
            vec![PluginSlash {
                name: "plug".into(),
                description: "A plugin command".into(),
                plugin: "Plugger".into(),
            }]
            .into(),
        ));
        let list = components::slash_menu::entries_with(
            &Capabilities::default(),
            &[app_plug()],
            "plug",
            cx,
        );
        let plugs: Vec<_> = list.iter().filter(|e| &*e.name == "plug").collect();
        assert_eq!(plugs.len(), 1);
        assert_eq!(
            plugs[0].source,
            components::slash_menu::SlashSource::Workspace
        );
    });
}
