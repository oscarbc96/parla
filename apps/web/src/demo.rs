//! The demo page (`parla-mode` `demo`): the invented workspace of
//! `domain::test_support::demo`, served by an in-memory provider. No server, no
//! sign-in, and nothing leaves the browser. Behind the `demo` feature, so the
//! app a server embeds carries none of it.

use std::rc::Rc;
use std::sync::Arc;

use domain::ChatProvider;
use domain::test_support::demo::demo_workspace;
use settings::WorkspaceKey;

use crate::{Started, Starter};

/// The workspace id of the demo (the invented provider's id too).
pub const WORKSPACE: &str = "demo";

/// The conversation the demo opens on.
pub const CONVERSATION: &str = domain::test_support::demo::CONVERSATION;

/// The key [`starter`] is asked for.
pub fn workspace_key() -> WorkspaceKey {
    WorkspaceKey::new(WORKSPACE, WORKSPACE)
}

/// Starts the demo workspace with messages timed against `now` (seconds).
pub fn starter(now: u64) -> Starter {
    Rc::new(move |_: WorkspaceKey, _: &mut gpui::App| {
        let provider = Arc::new(demo_workspace(now)) as Arc<dyn ChatProvider>;
        gpui::Task::ready(Ok(Started {
            encoder: native::encoder(),
            parser: native::parser(),
            ..Started::plain(provider)
        }))
    })
}
