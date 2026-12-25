//! LiveCalls on the session: joining a live call starts the app's own call
//! window or native audio (the call manager), else falls back to the
//! provider's app or the browser.

use components::{FileNotice, LiveCallSource};
use domain::{ConversationId, LiveCall, Member, UserId};
use gpui::{App, Context};
use settings::JoinWith;

use crate::call_manager::CallManagerHandle;
use crate::session::WorkspaceSession;

/// What joining a live_call did.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LiveCallOpen {
    /// Opened in the default browser.
    Browser(String),
    /// Handed to the provider's own app through the OS.
    App(String),
    /// Native audio was started; the call manager owns it.
    Native,
    /// The call window (helper process) was started; the call manager owns it.
    Window,
    /// The provider gave no URL: a toast tells the user to open it there.
    Toast,
}

/// Which URL `join_with` picks when no call manager is installed (tests and
/// headless builds): `window` is the browser then. The app's `CallManager`
/// builds the full ladder. Pure, so the choice is tested without a window.
pub(crate) fn choose(
    join_with: JoinWith,
    live_call_url: Option<String>,
    app_url: Option<String>,
) -> LiveCallOpen {
    match (join_with, live_call_url, app_url) {
        (JoinWith::ProviderApp, _, Some(u)) => LiveCallOpen::App(u),
        (JoinWith::Native | JoinWith::Window | JoinWith::Browser, Some(u), _) => {
            LiveCallOpen::Browser(u)
        }
        _ => LiveCallOpen::Toast,
    }
}

impl WorkspaceSession {
    /// Opens the live_call of `c` per `calls.join_with`: through the call manager
    /// (call window, then the fallback ladder) when the app installed one.
    pub fn open_live_call(&mut self, c: &ConversationId, cx: &mut Context<Self>) -> LiveCallOpen {
        self.clear_call_notice(cx);
        let manager = cx.try_global::<CallManagerHandle>().map(|h| h.0.clone());
        let out = match manager {
            Some(m) => {
                let calls = self.settings(cx).calls.clone();
                let (ws, provider) = (self.provider.workspace().clone(), self.provider.clone());
                m.update(cx, |m, cx| m.join(&ws, c.clone(), provider, &calls, cx))
            }
            None => {
                let join_with = self.settings(cx).calls.join_with;
                let out = choose(
                    join_with,
                    self.provider.live_call_url(c),
                    self.provider.app_url(c),
                );
                if let LiveCallOpen::Browser(u) | LiveCallOpen::App(u) = &out {
                    cx.open_url(u);
                }
                out
            }
        };
        if out == LiveCallOpen::Toast {
            self.call_notice(i18n::LocalizedText::new("parla", "live-call-open-in"), cx);
        }
        out
    }

    /// Starts a new live_call in `c` through the call manager and opens it like
    /// a join. Without a call manager there is no way to start one: a notice
    /// says so.
    pub fn start_live_call(&mut self, c: &ConversationId, cx: &mut Context<Self>) -> LiveCallOpen {
        self.clear_call_notice(cx);
        let manager = cx.try_global::<CallManagerHandle>().map(|h| h.0.clone());
        match manager {
            Some(m) => {
                let calls = self.settings(cx).calls.clone();
                let (ws, provider) = (self.provider.workspace().clone(), self.provider.clone());
                m.update(cx, |m, cx| m.start(&ws, c.clone(), provider, &calls, cx))
            }
            None => {
                self.call_notice(
                    i18n::LocalizedText::new("parla", "live-call-start-failed"),
                    cx,
                );
                LiveCallOpen::Toast
            }
        }
    }

    /// Rings `users` into the running live call of `c` (Add people). Nothing
    /// goes out where the provider cannot ring; a failure shows as a toast.
    pub fn invite_to_live_call(
        &mut self,
        c: ConversationId,
        users: Vec<UserId>,
        cx: &mut Context<Self>,
    ) {
        self.apply(
            domain::Input::InviteToLiveCall {
                conversation: c,
                users,
            },
            cx,
        );
    }

    /// Drops what an earlier join or start said: a new attempt speaks for
    /// itself, and a call that connects must not sit under "could not start".
    /// Other notices (a failed upload or edit) stay.
    fn clear_call_notice(&mut self, cx: &mut Context<Self>) {
        let stale = matches!(
            &self.files.notice,
            Some(FileNotice::Error(t)) if matches!(
                t.id.as_ref(),
                "live-call-start-failed"
                    | "live-call-open-in"
                    | "call-native-fallback-browser"
                    | "call-native-fallback-app"
            )
        );
        if stale {
            self.files.notice = None;
            self.touch_timeline(cx);
        }
    }

    /// The call this device is in changed; the timeline draws its card again.
    pub(crate) fn set_call_here(
        &mut self,
        here: Option<(ConversationId, components::LiveCallHere)>,
        cx: &mut Context<Self>,
    ) {
        if self.call_here != here {
            self.call_here = here;
            self.touch_timeline(cx);
        }
    }

    /// Shows a call notice as the workspace's toast. "Open this live_call in
    /// {provider}" gets the provider's name.
    pub(crate) fn call_notice(&mut self, text: i18n::LocalizedText, cx: &mut Context<Self>) {
        let text = if text.id.as_ref() == "live-call-open-in" {
            text.with(
                "provider",
                components::TimelineSource::provider_name(self).to_string(),
            )
        } else {
            text
        };
        self.files.notice = Some(FileNotice::Error(text));
        self.touch_timeline(cx);
    }

    /// The workspace's live_calls changed: lets the call manager end a call whose
    /// live_call is over.
    pub(crate) fn sync_call(&self, cx: &mut Context<Self>) {
        if let Some(m) = cx.try_global::<CallManagerHandle>().map(|h| h.0.clone()) {
            let ws = self.provider.workspace().clone();
            m.update(cx, |m, cx| m.live_calls_changed(&ws, &self.state, cx));
        }
    }
}

impl LiveCallSource for WorkspaceSession {
    fn live_call(&self, c: &ConversationId) -> Option<&LiveCall> {
        self.state.live_calls.get(c)
    }

    fn self_user(&self) -> Option<&UserId> {
        self.state.self_user.as_ref()
    }

    fn member(&self, u: &UserId) -> Option<&Member> {
        self.state.members.get(u)
    }

    fn join_live_call(&mut self, c: ConversationId, cx: &mut App) {
        self.defer_to(cx, move |s, cx| s.apply(domain::Input::JoinLiveCall(c), cx));
    }

    fn start_live_call(&mut self, c: ConversationId, cx: &mut App) {
        self.defer_to(cx, move |s, cx| {
            s.apply(domain::Input::StartLiveCall(c), cx)
        });
    }

    fn can_start_live_call(&self) -> bool {
        self.state.caps.live_calls
    }

    fn in_call_here(&self, c: &ConversationId, cx: &App) -> bool {
        cx.try_global::<CallManagerHandle>()
            .is_some_and(|h| h.0.read(cx).in_call_for(self.provider.workspace(), c, cx))
    }
}
