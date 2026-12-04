//! The MCP confirmation window: one prompt window per request,
//! queued one at a time, closed by the user, the app or the server's timeout,
//! also without a main window.

use std::sync::Arc;
use std::time::Duration;

use components::{ApproveWrite, ApproveWriteForSession, ConfirmWriteView, DeclineWrite};
use domain::Capabilities;
use futures::FutureExt as _;
use gpui::{AnyWindowHandle, TestAppContext};
use mcp::audit::ClientInfo;
use mcp::backend::WorkspaceInfo;
use mcp::confirm::{Confirmation, Confirmer, WriteAction, WriteRequest};
use mcp::limits::ClientId;
use parla::mcp_backend::Hop;
use parla::write_confirm_window::{ConfirmQueue, WindowConfirmer};
use settings::WorkspaceKey;

fn request(text: &str) -> WriteRequest {
    WriteRequest {
        client: ClientInfo {
            id: ClientId(1),
            name: Arc::from("claude-code"),
            key_name: Arc::from("claude-code"),
            peer_pid: Some(7),
        },
        workspace: WorkspaceInfo {
            key: WorkspaceKey::new("fake", "W1"),
            name: Arc::from("Acme"),
            provider_display: Arc::from("Fakechat"),
            self_user: None,
            caps: Capabilities::default(),
        },
        as_user: None,
        in_app: false,
        action: WriteAction::Send {
            conversation_name: Arc::from("general"),
            thread: None,
            broadcast: false,
            text: Arc::from(text),
        },
    }
}

fn confirmer(cx: &mut TestAppContext) -> WindowConfirmer {
    cx.update(|cx| {
        themes::init_default(cx);
        components::init(cx);
        WindowConfirmer::new(Hop::start(cx))
    })
}

fn settle(cx: &mut TestAppContext) {
    for _ in 0..5 {
        cx.run_until_parked();
    }
}

fn window(cx: &mut TestAppContext) -> Option<AnyWindowHandle> {
    cx.update(|cx| ConfirmQueue::window(cx))
}

fn prompt_text(cx: &mut TestAppContext) -> String {
    let w = window(cx)
        .expect("a prompt")
        .downcast::<ConfirmWriteView>()
        .unwrap();
    cx.update(|cx| w.read(cx).unwrap().body())
}

fn answer(cx: &mut TestAppContext, action: impl gpui::Action) {
    let w = window(cx).expect("a prompt");
    cx.dispatch_action(w, action);
    settle(cx);
}

/// Gives the prompt focus and waits out the arming delay.
fn arm(cx: &mut TestAppContext) {
    let w = window(cx).expect("a prompt");
    cx.update(|cx| {
        w.update(cx, |_, window, _| window.activate_window())
            .unwrap()
    });
    settle(cx);
    cx.executor().advance_clock(Duration::from_millis(1100));
    settle(cx);
}

#[gpui::test]
async fn closing_window_declines(cx: &mut TestAppContext) {
    let c = confirmer(cx);
    let mut f = c.confirm(request("hi"));
    settle(cx);
    let w = window(cx).expect("the prompt opened");
    assert_eq!(prompt_text(cx), "hi");
    cx.update(|cx| w.update(cx, |_, window, _| window.remove_window()).unwrap());
    settle(cx);
    assert_eq!((&mut f).now_or_never(), Some(Confirmation::Declined));
    assert!(window(cx).is_none());
}

#[gpui::test]
async fn requests_queue_one_window_at_a_time(cx: &mut TestAppContext) {
    let c = confirmer(cx);
    let mut first = c.confirm(request("first"));
    let mut second = c.confirm(request("second"));
    settle(cx);
    assert_eq!(cx.update(|cx| cx.windows().len()), 1);
    assert_eq!(cx.update(|cx| ConfirmQueue::waiting(cx)), 1);
    assert_eq!(prompt_text(cx), "first");
    assert!((&mut second).now_or_never().is_none());
    answer(cx, DeclineWrite);
    assert_eq!((&mut first).now_or_never(), Some(Confirmation::Declined));
    // The oldest goes first, the next one takes its place.
    assert_eq!(cx.update(|cx| cx.windows().len()), 1);
    assert_eq!(prompt_text(cx), "second");
    arm(cx);
    answer(cx, ApproveWrite);
    assert_eq!((&mut second).now_or_never(), Some(Confirmation::Approved));
    assert!(window(cx).is_none());
    assert_eq!(cx.update(|cx| cx.windows().len()), 0);
}

#[gpui::test]
async fn timeout_closes_window(cx: &mut TestAppContext) {
    let c = confirmer(cx);
    let f = c.confirm(request("hi"));
    let queued = c.confirm(request("later"));
    settle(cx);
    assert!(window(cx).is_some());
    // The server drops the wait at its timeout.
    drop(f);
    settle(cx);
    assert_eq!(prompt_text(cx), "later");
    drop(queued);
    settle(cx);
    assert!(window(cx).is_none());
    assert_eq!(cx.update(|cx| cx.windows().len()), 0);
}

#[gpui::test]
async fn headless_confirmation_opens_only_the_prompt(cx: &mut TestAppContext) {
    use parla::instance::{Hooks, Instance, LaunchMode};
    cx.executor().allow_parking();
    let rt = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(1)
        .enable_all()
        .build()
        .unwrap();
    let dir = if cfg!(unix) {
        tempfile::Builder::new()
            .prefix("t")
            .tempdir_in("/tmp")
            .unwrap()
    } else {
        tempfile::tempdir().unwrap()
    };
    let socket = dir.path().join("run").join("mcp.sock");
    let handle = rt.handle().clone();
    cx.update(|cx| {
        let hooks = Hooks {
            show: std::rc::Rc::new(|_| {}),
            quit: std::rc::Rc::new(|_| {}),
        };
        Instance::install(cx, &handle, &socket, LaunchMode::Headless, hooks).unwrap();
        assert!(Instance::is_headless(cx));
    });
    let c = confirmer(cx);
    let mut f = c.confirm(request("hi"));
    settle(cx);
    assert_eq!(cx.update(|cx| cx.windows().len()), 1, "only the prompt");
    assert!(cx.update(|cx| Instance::is_headless(cx)), "still headless");
    answer(cx, DeclineWrite);
    assert_eq!((&mut f).now_or_never(), Some(Confirmation::Declined));
    assert_eq!(cx.update(|cx| cx.windows().len()), 0);
}

#[gpui::test]
async fn always_for_this_session_answers_for_the_session(cx: &mut TestAppContext) {
    let c = confirmer(cx);
    let mut f = c.confirm(request("hi"));
    settle(cx);
    arm(cx);
    answer(cx, ApproveWriteForSession);
    assert_eq!(
        (&mut f).now_or_never(),
        Some(Confirmation::ApprovedForSession)
    );
    assert!(window(cx).is_none());
}

#[gpui::test]
async fn the_idle_lock_declines_the_open_and_the_queued_prompts(cx: &mut TestAppContext) {
    let c = confirmer(cx);
    let mut first = c.confirm(request("first"));
    let mut second = c.confirm(request("second"));
    settle(cx);
    assert!(window(cx).is_some());
    cx.update(parla::write_confirm_window::decline_all);
    settle(cx);
    assert_eq!((&mut first).now_or_never(), Some(Confirmation::Declined));
    assert_eq!((&mut second).now_or_never(), Some(Confirmation::Declined));
    assert!(window(cx).is_none());
    assert_eq!(cx.update(|cx| ConfirmQueue::waiting(cx)), 0);
}

fn plugin_request(text: &str) -> write_confirm::WriteRequest {
    plugin_request_of("standup-bot", text)
}

fn plugin_request_of(id: &str, text: &str) -> write_confirm::WriteRequest {
    write_confirm::WriteRequest::new(
        write_confirm::Requester::Plugin {
            id: Arc::from(id),
            name: Arc::from("Standup Bot"),
            source: write_confirm::PluginSource::Registry,
        },
        write_confirm::Workspace {
            key: WorkspaceKey::new("fake", "W1"),
            name: Arc::from("Acme"),
        },
        None,
        WriteAction::Send {
            conversation_name: Arc::from("general"),
            thread: None,
            broadcast: false,
            text: Arc::from(text),
        },
    )
}

#[gpui::test]
async fn plugin_and_mcp_requests_share_one_window_queue(cx: &mut TestAppContext) {
    let c = confirmer(cx);
    let mut agent = Confirmer::confirm(&c, request("from the agent"));
    let mut plugin = write_confirm::Confirmer::confirm(&c, plugin_request("from the plugin"));
    settle(cx);
    assert_eq!(cx.update(|cx| cx.windows().len()), 1);
    assert_eq!(prompt_text(cx), "from the agent");
    answer(cx, DeclineWrite);
    assert_eq!((&mut agent).now_or_never(), Some(Confirmation::Declined));
    assert_eq!(prompt_text(cx), "from the plugin");
    arm(cx);
    // Tick "Allow without asking in #general", then allow.
    let w = window(cx).unwrap().downcast::<ConfirmWriteView>().unwrap();
    let mut vcx = gpui::VisualTestContext::from_window(w.into(), cx);
    let at = vcx
        .debug_bounds("confirm-write-remember")
        .expect("drawn")
        .center();
    vcx.simulate_click(at, gpui::Modifiers::none());
    answer(cx, ApproveWrite);
    assert_eq!(
        (&mut plugin).now_or_never(),
        Some(write_confirm::Confirmation::Approved { remember: true })
    );
    assert!(window(cx).is_none());
}

/// A plugin's command goes through the same window and the same queue as an
/// MCP write: one prompt at a time, the command and its text shown apart.
#[gpui::test]
async fn a_plugin_command_is_asked_in_the_same_window_queue(cx: &mut TestAppContext) {
    let c = confirmer(cx);
    let command = write_confirm::WriteRequest::command(
        write_confirm::Requester::Plugin {
            id: Arc::from("github"),
            name: Arc::from("GitHub"),
            source: write_confirm::PluginSource::Registry,
        },
        "gh",
        [
            "pr",
            "review",
            "385",
            "-R",
            "northwind/parla",
            "--approve",
            "--body=\u{2026}",
        ],
        Some("Ship it"),
    );
    let mut mcp_first = Confirmer::confirm(&c, request("first"));
    let mut plugin = write_confirm::Confirmer::confirm(&c, command.clone());
    settle(cx);
    assert_eq!(cx.update(|cx| cx.windows().len()), 1);
    assert_eq!(cx.update(|cx| ConfirmQueue::waiting(cx)), 1);
    assert!((&mut plugin).now_or_never().is_none());
    answer(cx, DeclineWrite);
    assert_eq!(
        (&mut mcp_first).now_or_never(),
        Some(Confirmation::Declined)
    );

    // The command's prompt took its place.
    assert_eq!(prompt_text(cx), "Ship it");
    let w = window(cx).unwrap().downcast::<ConfirmWriteView>().unwrap();
    let (title, line) = cx.update(|cx| {
        let l = i18n::gpui::localizer(cx);
        let v = w.read(cx).unwrap();
        (v.title(&l), v.request().action.command_line())
    });
    assert_eq!(title, "GitHub wants to run gh");
    assert_eq!(
        line.as_deref(),
        Some("gh pr review 385 -R northwind/parla --approve --body=\u{2026}")
    );
    // Escape (the decline action) answers no and closes it.
    answer(cx, DeclineWrite);
    assert_eq!(
        (&mut plugin).now_or_never(),
        Some(write_confirm::Confirmation::Declined)
    );
    assert!(window(cx).is_none());

    // Allowed after the lock: yes, and never remembered.
    let mut again = write_confirm::Confirmer::confirm(&c, command);
    settle(cx);
    arm(cx);
    answer(cx, ApproveWrite);
    assert_eq!(
        (&mut again).now_or_never(),
        Some(write_confirm::Confirmation::Approved { remember: false })
    );
    // Dropping the wait (the caller's timeout) withdraws a prompt.
    drop(again);
    assert!(window(cx).is_none());
}

/// A plugin that is disabled or uninstalled while its write prompt is open
/// (or queued) can no longer be approved: the prompt closes, the request is
/// declined, and another requester's prompt moves up.
#[gpui::test]
async fn a_stopped_plugins_prompts_are_declined_and_others_stay(cx: &mut TestAppContext) {
    let c = confirmer(cx);
    let mut plugin = write_confirm::Confirmer::confirm(&c, plugin_request("from the plugin"));
    let mut queued_plugin =
        write_confirm::Confirmer::confirm(&c, plugin_request("also from the plugin"));
    let mut mcp = Confirmer::confirm(&c, request("from mcp"));
    settle(cx);
    assert_eq!(prompt_text(cx), "from the plugin");
    assert_eq!(cx.update(|cx| ConfirmQueue::waiting(cx)), 2);

    cx.update(|cx| parla::write_confirm_window::decline_plugin("standup-bot", cx));
    settle(cx);
    assert!(matches!(
        (&mut plugin).now_or_never(),
        Some(write_confirm::Confirmation::Declined)
    ));
    assert!(matches!(
        (&mut queued_plugin).now_or_never(),
        Some(write_confirm::Confirmation::Declined)
    ));
    // The MCP prompt is the one on screen now, and can still be approved.
    assert_eq!(prompt_text(cx), "from mcp");
    assert!((&mut mcp).now_or_never().is_none());
    assert_eq!(cx.update(|cx| ConfirmQueue::waiting(cx)), 0);
}

/// Another plugin's prompt is not touched.
#[gpui::test]
async fn stopping_one_plugin_keeps_another_plugins_prompt(cx: &mut TestAppContext) {
    let c = confirmer(cx);
    let mut plugin = write_confirm::Confirmer::confirm(&c, plugin_request("from the plugin"));
    settle(cx);
    cx.update(|cx| parla::write_confirm_window::decline_plugin("another-plugin", cx));
    settle(cx);
    assert_eq!(prompt_text(cx), "from the plugin");
    assert!((&mut plugin).now_or_never().is_none());
}

/// An approval that comes after the requester stopped is a no, a queued
/// prompt of a stopped requester is never shown, and another plugin's prompt
/// is shown next and can still be approved.
#[gpui::test]
async fn a_stopped_requesters_prompts_are_never_approved_and_others_are(cx: &mut TestAppContext) {
    use std::sync::atomic::{AtomicBool, Ordering};
    let c = confirmer(cx);
    let live = Arc::new(AtomicBool::new(true));
    let watch = |live: &Arc<AtomicBool>| -> write_confirm::Liveness {
        let live = live.clone();
        Arc::new(move || live.load(Ordering::SeqCst))
    };
    let mut first =
        write_confirm::Confirmer::confirm_while(&c, plugin_request("one"), watch(&live));
    let mut queued =
        write_confirm::Confirmer::confirm_while(&c, plugin_request("two"), watch(&live));
    let mut other = write_confirm::Confirmer::confirm_while(
        &c,
        plugin_request_of("another-plugin", "three"),
        Arc::new(|| true),
    );
    settle(cx);
    assert_eq!(prompt_text(cx), "one");

    live.store(false, Ordering::SeqCst);
    arm(cx);
    answer(cx, ApproveWrite);
    assert!(matches!(
        (&mut first).now_or_never(),
        Some(write_confirm::Confirmation::Declined)
    ));
    assert!(matches!(
        (&mut queued).now_or_never(),
        Some(write_confirm::Confirmation::Declined)
    ));
    assert_eq!(prompt_text(cx), "three", "the other plugin is next");
    arm(cx);
    answer(cx, ApproveWrite);
    assert!(matches!(
        (&mut other).now_or_never(),
        Some(write_confirm::Confirmation::Approved { .. })
    ));
}

/// A prompt of the live generation, queued before the stop of the old one is
/// handled, stays; the old generation's prompt is declined.
#[gpui::test]
async fn a_stop_declines_only_prompts_of_a_gone_instance(cx: &mut TestAppContext) {
    use std::sync::atomic::{AtomicBool, Ordering};
    let c = confirmer(cx);
    let old = Arc::new(AtomicBool::new(false));
    let new = Arc::new(AtomicBool::new(true));
    let watch = |live: &Arc<AtomicBool>| -> write_confirm::Liveness {
        let live = live.clone();
        Arc::new(move || live.load(Ordering::SeqCst))
    };
    let mut stale = write_confirm::Confirmer::confirm_while(&c, plugin_request("old"), watch(&old));
    let mut live = write_confirm::Confirmer::confirm_while(&c, plugin_request("new"), watch(&new));
    settle(cx);
    cx.update(|cx| parla::write_confirm_window::decline_plugin("standup-bot", cx));
    settle(cx);
    assert!(matches!(
        (&mut stale).now_or_never(),
        Some(write_confirm::Confirmation::Declined)
    ));
    assert_eq!(prompt_text(cx), "new");
    assert!((&mut live).now_or_never().is_none());
    arm(cx);
    answer(cx, ApproveWrite);
    assert!(matches!(
        (&mut live).now_or_never(),
        Some(write_confirm::Confirmation::Approved { .. })
    ));
}

/// The manager's `reloaded` and `stopped` both close the plugin's views and
/// decline the prompts of the instance that is gone (its liveness is false),
/// keep a live instance's prompt and another plugin's.
#[gpui::test]
async fn a_reload_and_a_stop_decline_stale_prompts(cx: &mut TestAppContext) {
    use parla::plugins::ui::{UiBridge, UiSink as _};
    use std::sync::atomic::{AtomicBool, Ordering};
    let c = confirmer(cx);
    cx.update(parla::plugins::ui::install);
    let bridge = cx.update(|cx| cx.global::<UiBridge>().clone());
    let flag = |on: bool| Arc::new(AtomicBool::new(on));
    let watch = |live: &Arc<AtomicBool>| -> write_confirm::Liveness {
        let live = live.clone();
        Arc::new(move || live.load(Ordering::SeqCst))
    };
    let old = flag(true);
    let mut plugin =
        write_confirm::Confirmer::confirm_while(&c, plugin_request("mine"), watch(&old));
    let mut other = write_confirm::Confirmer::confirm_while(
        &c,
        plugin_request_of("another-plugin", "theirs"),
        Arc::new(|| true),
    );
    settle(cx);
    // Reload: the old instance's generation went stale first.
    old.store(false, Ordering::SeqCst);
    let mut fresh =
        write_confirm::Confirmer::confirm_while(&c, plugin_request("fresh"), Arc::new(|| true));
    bridge.reloaded("standup-bot");
    settle(cx);
    assert!(matches!(
        (&mut plugin).now_or_never(),
        Some(write_confirm::Confirmation::Declined)
    ));
    assert_eq!(prompt_text(cx), "theirs");
    assert!((&mut fresh).now_or_never().is_none());

    // A stop of a plugin whose prompt is stale declines it too.
    let gone = flag(false);
    let mut stale =
        write_confirm::Confirmer::confirm_while(&c, plugin_request("stale"), watch(&gone));
    settle(cx);
    bridge.stopped("standup-bot");
    settle(cx);
    assert!(matches!(
        (&mut stale).now_or_never(),
        Some(write_confirm::Confirmation::Declined)
    ));
    assert_eq!(prompt_text(cx), "theirs");
    arm(cx);
    answer(cx, ApproveWrite);
    assert!(matches!(
        (&mut other).now_or_never(),
        Some(write_confirm::Confirmation::Approved { .. })
    ));
}
