use std::cell::RefCell;
use std::rc::Rc;

use components::composer::AcceptCompletion;
use components::{Cancel, Composer, ComposerEvent, ComposerSource, Send};
use domain::test_support::{cid, uid};
use domain::{
    Capabilities, ConversationId, MessageWindow, RemindTarget, SlashCommand, SlashError, UserId,
};
use gpui::{
    AppContext as _, Entity, Focusable as _, IntoElement, ParentElement as _, Styled as _,
    TestAppContext, VisualTestContext, div,
};
use i18n::Translate as _;

#[derive(Default)]
struct Log {
    commands: Vec<SlashCommand>,
    /// The conversation and the encoded `/msg` text each command came with.
    ran: Vec<(ConversationId, Option<String>)>,
    opened: Vec<ConversationId>,
}

struct Src {
    me: UserId,
    caps: Capabilities,
    log: Rc<RefCell<Log>>,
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
    fn provider_name(&self) -> &str {
        "Fake"
    }
    fn run_slash(
        &mut self,
        cmd: SlashCommand,
        here: &ConversationId,
        text: Option<String>,
        _: &mut gpui::App,
    ) -> Result<(), SlashError> {
        // The stand-in conversation is a direct message: channel commands refuse.
        if let SlashCommand::Topic(_) = cmd {
            return Err(SlashError::NotHere("topic".into()));
        }
        let mut log = self.log.borrow_mut();
        log.commands.push(cmd);
        log.ran.push((here.clone(), text));
        Ok(())
    }
    fn open_in_provider(&mut self, c: &ConversationId, _: &mut gpui::App) {
        self.log.borrow_mut().opened.push(c.clone());
    }
}

type Events = Rc<RefCell<Vec<ComposerEvent>>>;

fn all_caps() -> Capabilities {
    Capabilities {
        reminders: true,
        dnd: true,
        status: true,
        presence: true,
        channel_admin: true,
        me_messages: true,
        ..Default::default()
    }
}

fn setup(
    cx: &mut TestAppContext,
    caps: Capabilities,
) -> (
    Entity<Composer<Src>>,
    Events,
    Rc<RefCell<Log>>,
    &mut VisualTestContext,
) {
    cx.update(|cx| {
        themes::init_default(cx);
        components::init(cx);
    });
    let log = Rc::<RefCell<Log>>::default();
    let l = log.clone();
    let src = cx.new(move |_| Src {
        me: uid("u0"),
        caps,
        log: l,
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
    (view, events, log, vcx)
}

fn text(v: &Entity<Composer<Src>>, vcx: &mut VisualTestContext) -> String {
    v.read_with(vcx, |c, cx| c.text(cx).to_string())
}

fn names(v: &Entity<Composer<Src>>, vcx: &mut VisualTestContext) -> Option<Vec<&'static str>> {
    v.read_with(vcx, |c, _| {
        // Every row here is a built-in, so its name is one of these.
        const BUILTIN: [&str; 15] = [
            "remind", "dnd", "status", "away", "active", "invite", "topic", "leave", "mute", "msg",
            "me", "collapse", "expand", "shrug", "gif",
        ];
        c.slash_items().map(|i| {
            i.iter()
                .map(|e| {
                    *BUILTIN
                        .iter()
                        .find(|n| **n == &*e.name)
                        .expect("a built-in")
                })
                .collect()
        })
    })
}

#[gpui::test]
fn slash_menu_lists_capable_commands(cx: &mut TestAppContext) {
    let (v, _e, _l, vcx) = setup(cx, all_caps());
    assert_eq!(names(&v, vcx), None);
    vcx.simulate_input("/");
    assert_eq!(
        names(&v, vcx),
        Some(vec![
            "remind", "dnd", "status", "away", "active", "invite", "topic", "leave", "mute", "msg",
            "me", "collapse", "expand", "shrug"
        ])
    );
    vcx.simulate_input("a");
    assert_eq!(names(&v, vcx), Some(vec!["away", "active"]));
    vcx.simulate_input("w");
    assert_eq!(names(&v, vcx), Some(vec!["away"]));
    // A space ends the command name: the menu closes.
    vcx.simulate_input(" ");
    assert_eq!(names(&v, vcx), None);

    let (v, _e, _l, vcx) = setup(
        cx,
        Capabilities {
            reminders: true,
            ..Default::default()
        },
    );
    vcx.simulate_input("/");
    assert_eq!(
        names(&v, vcx),
        Some(vec!["remind", "mute", "msg", "collapse", "expand", "shrug"])
    );

    // /mute, /msg, /collapse, /expand and /shrug need no capability.
    let (v, _e, _l, vcx) = setup(cx, Capabilities::default());
    vcx.simulate_input("/");
    assert_eq!(
        names(&v, vcx),
        Some(vec!["mute", "msg", "collapse", "expand", "shrug"])
    );

    // /me follows the me-message capability.
    let (v, _e, _l, vcx) = setup(
        cx,
        Capabilities {
            me_messages: true,
            ..Default::default()
        },
    );
    vcx.simulate_input("/");
    assert_eq!(
        names(&v, vcx),
        Some(vec!["mute", "msg", "me", "collapse", "expand", "shrug"])
    );

    // The channel commands follow channel admin.
    let (v, _e, _l, vcx) = setup(
        cx,
        Capabilities {
            channel_admin: true,
            ..Default::default()
        },
    );
    vcx.simulate_input("/");
    assert_eq!(
        names(&v, vcx),
        Some(vec![
            "invite", "topic", "leave", "mute", "msg", "collapse", "expand", "shrug"
        ])
    );
}

#[gpui::test]
fn menu_is_only_for_an_empty_composer_start(cx: &mut TestAppContext) {
    let (v, _e, _l, vcx) = setup(cx, all_caps());
    vcx.simulate_input("hi /");
    assert_eq!(names(&v, vcx), None);
}

#[gpui::test]
fn menu_shows_usage_text(cx: &mut TestAppContext) {
    let (_v, _e, _l, vcx) = setup(cx, all_caps());
    let u = vcx.update(|_, cx| components::slash_menu::usage(cx.localizer(), "remind"));
    assert!(u.starts_with("/remind "), "{u}");
}

#[gpui::test]
fn tab_completes_the_selected_command(cx: &mut TestAppContext) {
    let (v, _e, _l, vcx) = setup(cx, all_caps());
    vcx.simulate_input("/re");
    vcx.dispatch_action(AcceptCompletion);
    assert_eq!(text(&v, vcx), "/remind ");
    assert_eq!(names(&v, vcx), None);
}

#[gpui::test]
fn enter_completes_a_partial_name_instead_of_running(cx: &mut TestAppContext) {
    let (v, e, l, vcx) = setup(cx, all_caps());
    vcx.simulate_input("/st");
    vcx.dispatch_action(Send);
    assert_eq!(text(&v, vcx), "/status ");
    assert!(e.borrow().is_empty());
    assert!(l.borrow().commands.is_empty());
}

#[gpui::test]
fn escape_closes_the_menu(cx: &mut TestAppContext) {
    let (v, _e, _l, vcx) = setup(cx, all_caps());
    vcx.simulate_input("/");
    vcx.dispatch_action(Cancel);
    assert_eq!(names(&v, vcx), None);
    assert_eq!(text(&v, vcx), "/");
}

#[gpui::test]
fn remind_runs_instead_of_sending(cx: &mut TestAppContext) {
    let (v, e, l, vcx) = setup(cx, all_caps());
    vcx.simulate_input("/remind me stretch in 20 minutes");
    vcx.dispatch_action(Send);
    assert!(e.borrow().is_empty(), "not sent as a message");
    assert!(matches!(
        l.borrow().commands.as_slice(),
        [SlashCommand::Remind {
            target: RemindTarget::Me,
            ..
        }]
    ));
    assert_eq!(text(&v, vcx), "");
}

#[gpui::test]
fn exact_name_runs_a_no_argument_command(cx: &mut TestAppContext) {
    let (v, _e, l, vcx) = setup(cx, all_caps());
    vcx.simulate_input("/away");
    vcx.dispatch_action(Send);
    assert_eq!(l.borrow().commands, [SlashCommand::Away]);
    assert_eq!(text(&v, vcx), "");
}

#[gpui::test]
fn unknown_command_offers_open_in_provider(cx: &mut TestAppContext) {
    let (v, e, l, vcx) = setup(cx, all_caps());
    vcx.simulate_input("/giphy cats");
    vcx.dispatch_action(Send);
    assert!(e.borrow().is_empty() && l.borrow().commands.is_empty());
    assert_eq!(text(&v, vcx), "/giphy cats");
    let (msg, open) = vcx.update(|_, cx| {
        let c = v.read(cx);
        (c.slash_notice(cx.localizer()), c.slash_open_label(cx))
    });
    assert_eq!(msg.as_deref(), Some("/giphy is not supported in Parla"));
    assert_eq!(open.as_deref(), Some("Open in Fake"));
    vcx.update(|_, cx| v.update(cx, |c, cx| c.open_in_provider(cx)));
    assert_eq!(l.borrow().opened, [cid("C1")]);
}

#[gpui::test]
fn command_without_capability_is_unsupported(cx: &mut TestAppContext) {
    let (v, e, l, vcx) = setup(cx, Capabilities::default());
    vcx.simulate_input("/away");
    vcx.dispatch_action(Send);
    assert!(e.borrow().is_empty() && l.borrow().commands.is_empty());
    assert_eq!(text(&v, vcx), "/away");
    let msg = vcx.update(|_, cx| v.read(cx).slash_notice(cx.localizer()));
    assert_eq!(msg.as_deref(), Some("/away is not supported in Parla"));
}

#[gpui::test]
fn usage_error_keeps_text(cx: &mut TestAppContext) {
    let (v, e, l, vcx) = setup(cx, all_caps());
    vcx.simulate_input("/dnd banana");
    vcx.dispatch_action(Send);
    assert!(e.borrow().is_empty() && l.borrow().commands.is_empty());
    assert_eq!(text(&v, vcx), "/dnd banana");
    let (msg, open) = vcx.update(|_, cx| {
        let c = v.read(cx);
        (c.slash_notice(cx.localizer()), c.slash_open_label(cx))
    });
    assert!(msg.unwrap().starts_with("/dnd "));
    assert_eq!(open, None);
    // Typing again clears the notice.
    vcx.simulate_input("!");
    assert_eq!(
        vcx.update(|_, cx| v.read(cx).slash_notice(cx.localizer())),
        None
    );
}

#[gpui::test]
fn ordinary_text_still_sends(cx: &mut TestAppContext) {
    let (_v, e, l, vcx) = setup(cx, all_caps());
    vcx.simulate_input("hello /remind");
    vcx.dispatch_action(Send);
    assert_eq!(e.borrow().len(), 1);
    assert!(l.borrow().commands.is_empty());
}

const SHRUG: &str = "\u{af}\\_(\u{30c4})_/\u{af}";

#[gpui::test]
fn shrug_appends_the_shrug_and_sends_a_message(cx: &mut TestAppContext) {
    let (v, e, l, vcx) = setup(cx, Capabilities::default());
    vcx.simulate_input("/shrug no idea");
    vcx.dispatch_action(Send);
    assert!(l.borrow().commands.is_empty(), "not a provider command");
    assert_eq!(
        *e.borrow(),
        [ComposerEvent::Submit {
            body: domain::ComposedText::plain(&format!("no idea {SHRUG}"))
        }]
    );
    assert_eq!(text(&v, vcx), "");
}

#[gpui::test]
fn bare_shrug_sends_just_the_shrug(cx: &mut TestAppContext) {
    let (_v, e, _l, vcx) = setup(cx, Capabilities::default());
    vcx.simulate_input("/SHRUG");
    vcx.dispatch_action(Send);
    assert_eq!(
        *e.borrow(),
        [ComposerEvent::Submit {
            body: domain::ComposedText::plain(SHRUG)
        }]
    );
}

#[gpui::test]
fn every_row_has_a_one_line_description(cx: &mut TestAppContext) {
    let (_v, _e, _l, vcx) = setup(cx, all_caps());
    vcx.update(|_, cx| {
        for n in [
            "remind", "dnd", "status", "away", "active", "invite", "topic", "leave", "mute", "msg",
            "me", "collapse", "expand", "shrug",
        ] {
            let d = components::slash_menu::description(cx.localizer(), n);
            assert!(!d.is_empty() && !d.contains('\n'), "{n}: {d}");
        }
    });
}

#[gpui::test]
fn menu_rows_draw_their_description(cx: &mut TestAppContext) {
    let (_v, _e, _l, vcx) = setup(cx, all_caps());
    vcx.simulate_input("/");
    vcx.run_until_parked();
    assert!(vcx.debug_bounds("slash-desc-0").is_some());
}

#[gpui::test]
fn the_menu_has_a_header_aligned_columns_source_tags_and_a_footer(cx: &mut TestAppContext) {
    let (_v, _e, _l, vcx) = setup(cx, all_caps());
    vcx.simulate_input("/");
    vcx.run_until_parked();
    assert!(vcx.debug_bounds("slash-header").is_some());
    assert!(vcx.debug_bounds("slash-footer").is_some());
    let names = [
        "slash-name-0",
        "slash-name-1",
        "slash-name-2",
        "slash-name-3",
        "slash-name-4",
        "slash-name-5",
    ];
    let descs = [
        "slash-desc-0",
        "slash-desc-1",
        "slash-desc-2",
        "slash-desc-3",
        "slash-desc-4",
        "slash-desc-5",
    ];
    let srcs = [
        "slash-source-0",
        "slash-source-1",
        "slash-source-2",
        "slash-source-3",
        "slash-source-4",
        "slash-source-5",
    ];
    let mut get = |l: &[&'static str]| -> Vec<gpui::Bounds<gpui::Pixels>> {
        l.iter()
            .map(|s| vcx.debug_bounds(s).expect("drawn"))
            .collect()
    };
    let (n, d, s) = (get(&names), get(&descs), get(&srcs));
    for i in 1..6 {
        assert_eq!(d[i].left(), d[0].left(), "descriptions align");
        assert_eq!(s[i].right(), s[0].right(), "tags are right aligned");
        assert!(n[i].size.width >= themes::metrics::LAYOUT_COMMAND_NAME);
    }
}

#[gpui::test]
fn menu_rows_match_the_board(cx: &mut TestAppContext) {
    let (_v, _e, _l, vcx) = setup(cx, all_caps());
    vcx.simulate_input("/");
    vcx.run_until_parked();
    // A header row above the list and a footer of key hints.
    assert!(vcx.debug_bounds("slash-header").is_some());
    assert!(vcx.debug_bounds("slash-footer").is_some());
    for sel in [
        "slash-hint-move",
        "slash-hint-complete",
        "slash-hint-run",
        "slash-hint-close",
    ] {
        assert!(
            vcx.debug_bounds(sel).is_some(),
            "{sel} is drawn in the footer"
        );
    }
    // Every row draws its command name, its description and its source badge.
    let rows = [
        ("slash-name-0", "slash-desc-0", "slash-source-0"),
        ("slash-name-1", "slash-desc-1", "slash-source-1"),
        ("slash-name-2", "slash-desc-2", "slash-source-2"),
        ("slash-name-3", "slash-desc-3", "slash-source-3"),
        ("slash-name-4", "slash-desc-4", "slash-source-4"),
        ("slash-name-5", "slash-desc-5", "slash-source-5"),
    ];
    for (name, desc, src) in rows {
        for sel in [name, desc, src] {
            assert!(vcx.debug_bounds(sel).is_some(), "{sel} is drawn");
        }
    }
}

#[gpui::test]
fn the_source_badge_names_where_a_command_comes_from(cx: &mut TestAppContext) {
    use components::slash_menu::{SlashSource, entries};
    cx.update(|cx| {
        themes::init_default(cx);
        components::init(cx);
    });
    assert!(
        cx.update(|cx| entries(&all_caps(), "", cx))
            .iter()
            .all(|e| e.source == SlashSource::Builtin)
    );
    cx.update(|cx| {
        use i18n::Translate as _;
        let l = cx.localizer();
        let labels = [
            SlashSource::Builtin.label(l),
            SlashSource::Workspace.label(l),
            SlashSource::Plugin("Release notes".into()).label(l),
        ];
        assert_eq!(labels[0], "Built in");
        assert_eq!(labels[1], "Workspace");
        // Board ComposerExtras `.src.plug`: "Plugin · <plugin name>".
        assert_eq!(labels[2], "Plugin \u{b7} Release notes");
    });
}

/// Commands the installed plugins add follow the built-ins, filtered by the
/// typed name, each naming its plugin; one that shadows a built-in is left out.
#[gpui::test]
fn plugin_commands_follow_the_built_ins_and_name_their_plugin(cx: &mut TestAppContext) {
    use components::slash_menu::{PluginSlash, PluginSlashCommands, SlashSource, entries};
    cx.update(|cx| {
        themes::init_default(cx);
        components::init(cx);
        cx.set_global(PluginSlashCommands(
            vec![
                PluginSlash {
                    name: "release".into(),
                    description: "Draft release notes from merged PRs".into(),
                    plugin: "Release notes".into(),
                },
                PluginSlash {
                    name: "standup".into(),
                    description: "Post yesterday, today, blockers".into(),
                    plugin: "Standup".into(),
                },
                PluginSlash {
                    name: "remind".into(),
                    description: "Shadows the built-in".into(),
                    plugin: "Copycat".into(),
                },
            ]
            .into(),
        ));
    });
    let names = |p: &str, cx: &mut TestAppContext| -> Vec<(String, SlashSource)> {
        cx.update(|cx| entries(&all_caps(), p, cx))
            .into_iter()
            .map(|e| (e.name.to_string(), e.source))
            .collect()
    };
    let re = names("re", cx);
    assert_eq!(
        re,
        [
            ("remind".to_string(), SlashSource::Builtin),
            (
                "release".to_string(),
                SlashSource::Plugin("Release notes".into())
            ),
        ]
    );
    let all = names("", cx);
    assert_eq!(
        all.iter()
            .filter(|(_, s)| *s != SlashSource::Builtin)
            .count(),
        2
    );
    let release = cx
        .update(|cx| entries(&all_caps(), "rel", cx))
        .into_iter()
        .next()
        .unwrap();
    assert_eq!(
        release.description.as_deref(),
        Some("Draft release notes from merged PRs")
    );
}

#[gpui::test]
fn menu_rows_are_the_board_height(cx: &mut TestAppContext) {
    let (_v, _e, _l, vcx) = setup(cx, all_caps());
    vcx.simulate_input("/");
    vcx.run_until_parked();
    for sel in ["slash-row-0", "slash-row-1"] {
        let row = vcx.debug_bounds(sel).expect("row drawn");
        assert_eq!(row.size.height, themes::metrics::LAYOUT_SLASH_ROW, "{sel}");
    }
}

fn token(v: &Entity<Composer<Src>>, vcx: &mut VisualTestContext) -> Option<std::ops::Range<usize>> {
    v.read_with(vcx, |c, cx| {
        c.input().read(cx).token().map(|t| t.range.clone())
    })
}

#[test]
fn the_command_span_is_the_leading_slash_word() {
    use components::slash_menu::command_span;
    assert_eq!(command_span("/remind me at 3"), Some(0..7));
    assert_eq!(command_span("/away"), Some(0..5));
    assert_eq!(command_span("/"), None, "a bare slash is not a command yet");
    assert_eq!(command_span("/ x"), None);
    assert_eq!(command_span("hi /away"), None);
    assert_eq!(command_span(""), None);
}

/// A typed `/command` is drawn as a token (board ComposerExtras); it stays
/// one while arguments follow and goes when the slash is deleted.
#[gpui::test]
fn a_typed_command_is_marked_as_a_token(cx: &mut TestAppContext) {
    let (v, _e, _l, vcx) = setup(cx, all_caps());
    vcx.simulate_input("/");
    assert_eq!(token(&v, vcx), None);
    vcx.simulate_input("rem");
    assert_eq!(token(&v, vcx), Some(0..4));
    vcx.simulate_input("ind me");
    assert_eq!(token(&v, vcx), Some(0..7));
    vcx.simulate_keystrokes("cmd-a backspace");
    vcx.simulate_input("hello /away");
    assert_eq!(token(&v, vcx), None);
}

#[gpui::test]
fn the_composer_hands_the_command_its_conversation_and_msg_text(cx: &mut TestAppContext) {
    let (v, e, l, vcx) = setup(cx, all_caps());
    vcx.simulate_input("/leave");
    vcx.dispatch_action(Send);
    assert_eq!(l.borrow().commands, [SlashCommand::Leave]);
    assert_eq!(l.borrow().ran, [(cid("C1"), None)]);
    assert!(e.borrow().is_empty(), "a command is not a message");
    assert_eq!(text(&v, vcx), "");

    vcx.simulate_input("/msg @ana hello there");
    vcx.dispatch_action(Send);
    let log = l.borrow();
    assert!(matches!(
        log.commands.last(),
        Some(SlashCommand::Msg { .. })
    ));
    // The plain composer encodes as plain text.
    assert_eq!(log.ran[1], (cid("C1"), Some("hello there".into())));
    drop(log);

    vcx.simulate_input("/me waves hello");
    vcx.dispatch_action(Send);
    let log = l.borrow();
    assert_eq!(
        log.commands.last(),
        Some(&SlashCommand::Me("waves hello".into()))
    );
    assert_eq!(log.ran[2], (cid("C1"), Some("waves hello".into())));
}

#[gpui::test]
fn me_in_a_thread_composer_says_it_does_not_work_there(cx: &mut TestAppContext) {
    let (v, _e, l, vcx) = setup(cx, all_caps());
    vcx.update(|_, cx| {
        v.update(cx, |c, cx| {
            c.set_reply_root(Some(domain::test_support::mid("C1", "1.0")), cx)
        })
    });
    vcx.simulate_input("/me waves");
    vcx.dispatch_action(Send);
    assert!(l.borrow().commands.is_empty());
    assert_eq!(text(&v, vcx), "/me waves", "the line stays");
    let notice = vcx.update(|_, cx| v.read(cx).slash_notice(cx.localizer()));
    assert_eq!(notice.as_deref(), Some("/me does not work in a thread"));
}

#[gpui::test]
fn a_channel_command_in_a_direct_message_says_where_it_works(cx: &mut TestAppContext) {
    let (v, _e, l, vcx) = setup(cx, all_caps());
    vcx.simulate_input("/topic hi");
    vcx.dispatch_action(Send);
    assert!(l.borrow().commands.is_empty());
    assert_eq!(text(&v, vcx), "/topic hi", "the line stays");
    let notice = vcx.update(|_, cx| v.read(cx).slash_notice(cx.localizer()));
    assert_eq!(notice.as_deref(), Some("/topic works only in a channel"));
}

#[test]
fn words_after_keeps_the_spans_of_the_rest() {
    use domain::{ComposedSpan, ComposedText};
    let body = ComposedText::plain("/msg @ana  hello you ");
    let rest = components::slash_menu::words_after(&body, 2).unwrap();
    assert_eq!(rest.text.as_ref(), "hello you");
    assert!(components::slash_menu::words_after(&body, 4).is_some_and(|t| t.text.is_empty()));
    assert!(components::slash_menu::words_after(&body, 5).is_none());
    // A span inside the rest moves back by the removed prefix; one in the prefix goes.
    let text = "/msg @ana see #dev";
    let body = ComposedText::new(
        text,
        vec![
            ComposedSpan {
                range: 5..9,
                inline: domain::Inline::User {
                    id: uid("U1"),
                    label: None,
                },
            },
            ComposedSpan {
                range: 14..18,
                inline: domain::Inline::Conversation {
                    id: cid("C2"),
                    label: None,
                },
            },
        ],
    );
    let rest = components::slash_menu::words_after(&body, 2).unwrap();
    assert_eq!(rest.text.as_ref(), "see #dev");
    assert_eq!(rest.spans.len(), 1);
    assert_eq!(rest.spans[0].range, 4..8);
}

/// PAR-156: the menu floats over the conversation, never taking layout space.
#[gpui::test]
fn slash_menu_floats_without_moving_the_composer(cx: &mut TestAppContext) {
    let (_v, _e, _l, vcx) = setup(cx, all_caps());
    vcx.run_until_parked();
    let before = vcx.debug_bounds("composer-frame").expect("composer");
    vcx.simulate_input("/");
    vcx.run_until_parked();
    let menu = vcx.debug_bounds("slash-menu").expect("menu");
    let after = vcx.debug_bounds("composer-frame").expect("composer");
    assert_eq!(after, before, "the composer must not move");
    assert!(menu.bottom() <= after.top(), "{menu:?} over {after:?}");
    assert_eq!(menu.size.width, after.size.width);
}

/// PAR-156: at most a share of the window tall; the selected row scrolls into view.
#[gpui::test]
fn slash_menu_scrolls_to_the_selected_row(cx: &mut TestAppContext) {
    let (v, _e, _l, vcx) = setup(cx, all_caps());
    vcx.simulate_input("/");
    vcx.run_until_parked();
    let window = vcx.update(|w, _| w.viewport_size().height);
    let menu = vcx.debug_bounds("slash-menu").expect("menu");
    assert!(
        menu.size.height <= window * themes::metrics::SHARE_POPUP_HEIGHT,
        "{menu:?} in {window:?}"
    );
    let rows = v.read_with(vcx, |c, _| c.slash_items().map_or(0, <[_]>::len));
    for _ in 1..rows {
        vcx.simulate_keystrokes("down");
    }
    vcx.run_until_parked();
    let list = vcx.debug_bounds("slash-list").expect("list");
    let last = vcx
        .debug_bounds(Box::leak(
            format!("slash-row-{}", rows - 1).into_boxed_str(),
        ))
        .expect("row");
    assert!(
        last.top() >= list.top() && last.bottom() <= list.bottom(),
        "{last:?} in {list:?}"
    );
}

/// The composer where the app puts it, at the bottom of the window: at the top
/// its menu is above the window and nothing of it is painted.
struct Bottom(Entity<Composer<Src>>);

impl gpui::Render for Bottom {
    fn render(&mut self, _: &mut gpui::Window, _: &mut gpui::Context<Self>) -> impl IntoElement {
        div()
            .size_full()
            .flex()
            .flex_col()
            .justify_end()
            .child(self.0.clone())
    }
}

/// The list rises 4 px as it opens and the highlight slides between rows
/// (PAR-188).
#[gpui::test]
fn the_slash_menu_rises_and_its_highlight_slides(cx: &mut TestAppContext) {
    let (v, _e, _l, vcx) = setup(cx, all_caps());
    vcx.update(|w, cx| w.replace_root(cx, |_, _| Bottom(v)));
    vcx.run_until_parked();
    vcx.simulate_input("/");
    vcx.run_until_parked();
    let first = crate::common::top_of(vcx, "slash-header");
    crate::common::assert_does_not_grow(vcx, "slash-header");
    assert_eq!(
        first - crate::common::top_of(vcx, "slash-header"),
        themes::metrics::SPACE_2
    );
    assert!(vcx.debug_bounds("slash-highlight").is_none());
    crate::common::assert_no_frames(vcx);
    let from = crate::common::top_of(vcx, "slash-row-0");
    vcx.simulate_keystrokes("down");
    vcx.run_until_parked();
    let to = crate::common::top_of(vcx, "slash-row-1");
    crate::common::advance(vcx, themes::metrics::DURATION_FAST / 2);
    let at = crate::common::top_of(vcx, "slash-highlight");
    assert!(at > from && at < to, "{from:?} {at:?} {to:?}");
    crate::common::settle(vcx);
    assert!(vcx.debug_bounds("slash-highlight").is_none());
    crate::common::assert_no_frames(vcx);
}

fn the_slash_menu_is_at_once(cx: &mut TestAppContext) {
    let (_v, _e, _l, vcx) = setup(cx, all_caps());
    vcx.simulate_input("/");
    vcx.run_until_parked();
    let first = crate::common::top_of(vcx, "slash-header");
    vcx.simulate_keystrokes("down");
    vcx.run_until_parked();
    assert!(vcx.debug_bounds("slash-highlight").is_none());
    crate::common::assert_no_frames(vcx);
    assert_eq!(crate::common::top_of(vcx, "slash-header"), first);
}

#[gpui::test]
fn the_slash_menu_is_at_once_under_reduce_motion(cx: &mut TestAppContext) {
    cx.update(|cx| cx.set_reduce_motion(true));
    the_slash_menu_is_at_once(cx);
}

#[gpui::test]
fn the_slash_menu_is_at_once_when_frozen(cx: &mut TestAppContext) {
    cx.update(|cx| components::set_motion(cx, components::Motion::Frozen));
    the_slash_menu_is_at_once(cx);
}
