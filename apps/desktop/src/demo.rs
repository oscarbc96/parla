//! Opens the demo workspace (`PARLA_FIXTURE=demo`) on the view a product
//! screenshot needs. Compiled only with the `fixture` feature.

use std::sync::OnceLock;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use domain::test_support::{cid, demo};
use gpui::{App, Pixels, Size, WindowHandle, px, size};

use crate::root_view::{Phase, RootView};

/// Environment variable naming the view: `conversation` (the default),
/// `thread`, `switcher` or `search`.
const VIEW: &str = "PARLA_DEMO_VIEW";

/// Wide enough for the sidebar, a conversation and a side panel together.
const WINDOW: Size<Pixels> = size(px(1360.), px(860.));

/// How often, and how many times, the workspace is checked while it loads.
const WAIT: Duration = Duration::from_millis(50);
const TRIES: usize = 200;

/// The time the demo is seen at: when this process first asked.
pub fn now() -> u64 {
    static NOW: OnceLock<u64> = OnceLock::new();
    *NOW.get_or_init(|| {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_secs())
    })
}

/// Shows the view once the workspace has loaded.
pub fn open(window: WindowHandle<RootView>, cx: &mut App) {
    if let Err(error) = window.update(cx, |_, window, _| window.resize(WINDOW)) {
        crate::log::info(&format!("could not size the demo window: {error:#}"));
    }
    cx.spawn(async move |cx| {
        let conversation = cid(demo::CONVERSATION);
        for step in [select as Step, show] {
            for _ in 0..TRIES {
                let done =
                    window.update(cx, |root, window, cx| step(root, &conversation, window, cx));
                match done {
                    Ok(true) => break,
                    Ok(false) => cx.background_executor().timer(WAIT).await,
                    Err(_) => return,
                }
            }
        }
        crate::log::info("demo view shown");
    })
    .detach();
}

type Step = fn(
    &mut RootView,
    &domain::ConversationId,
    &mut gpui::Window,
    &mut gpui::Context<RootView>,
) -> bool;

/// Opens the conversation once the workspace knows it.
fn select(
    root: &mut RootView,
    conversation: &domain::ConversationId,
    _: &mut gpui::Window,
    cx: &mut gpui::Context<RootView>,
) -> bool {
    if *root.phase() != Phase::Ready {
        return false;
    }
    let Some(session) = root.session().cloned() else {
        return false;
    };
    let known = session
        .read(cx)
        .state()
        .conversations
        .contains_key(conversation);
    if known {
        session.update(cx, |s, cx| s.open(conversation.clone(), cx));
    }
    known
}

/// Opens the asked view once the conversation is on screen.
fn show(
    root: &mut RootView,
    conversation: &domain::ConversationId,
    window: &mut gpui::Window,
    cx: &mut gpui::Context<RootView>,
) -> bool {
    if root.shown_conversation() != Some(conversation) {
        return false;
    }
    match std::env::var(VIEW).as_deref() {
        Ok("thread") => root.open_thread_panel(demo::thread_root(now()), window, cx),
        Ok("switcher") => root.open_quick_switcher(window, cx),
        Ok("search") => {
            root.open_search(window, cx);
            if let Some(panel) = root.search_panel().cloned() {
                panel.update(cx, |p, cx| p.set_query(demo::SEARCH, cx));
            }
        }
        _ => {}
    }
    true
}
