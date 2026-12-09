//! The provider-facing sign-in contract: what a provider implements to sign
//! in ([`SignIn`]) and to add several workspaces at once ([`WorkspaceAdder`]).
//! No views live here, so providers depend on this crate instead of the
//! `components` UI crate. Values typed into fields are never logged or echoed.

use std::rc::Rc;

use futures::channel::mpsc::UnboundedSender;
use gpui::{App, Task, Window};
use settings::WorkspaceKey;

pub use sign_in::{
    AddState, AddStep, Candidate, Capability, RefreshOutcome, RefreshStep, SignInError,
    SignInField, SignInInsets, SignInOption, SignInText, WorkspaceChoice,
};

/// Height of the browser bar kept above a provider window (lock, waiting state,
/// private-window chip and Cancel), while the provider covers the rest.
pub const OVERLAY_TOP: gpui::Pixels = themes::metrics::LAYOUT_SIGN_IN_TOP;

/// Where a provider window starts, in window coordinates: below the host's
/// top inset (for example a transparent titlebar strip) and the browser bar.
pub fn overlay_top(top_inset: f32) -> f32 {
    top_inset.max(0.0) + OVERLAY_TOP.as_f32()
}

/// A live session that can add several workspaces, with the rows to show.
pub struct WorkspacePickerSession {
    pub choices: Vec<WorkspaceChoice>,
    pub adder: Rc<dyn WorkspaceAdder>,
    /// Workspaces already in Parla whose credentials this sign-in refreshed:
    /// the host restarts them whatever the user does with the list.
    pub refreshed: Vec<WorkspaceKey>,
    /// Added workspaces to refresh in the background in the picker session.
    pub refresh: Vec<String>,
}

/// What an option found: ready workspaces, or several workspaces to pick from.
pub enum SignInResult {
    Workspaces(Vec<Candidate>),
    /// Workspaces to restart or open immediately, with no picker step.
    Restart(Vec<Candidate>),
    Pick(WorkspacePickerSession),
}

/// What a provider offers on the sign-in screen.
pub trait SignIn: 'static {
    fn provider_name(&self) -> String;
    /// One line about the provider, under its name on the picker (catalog
    /// text, so it follows the interface language). `None` shows the name only.
    fn provider_description(&self) -> Option<SignInText> {
        None
    }
    /// What the provider can do, shown as chips on its picker card.
    fn provider_capabilities(&self) -> &'static [Capability] {
        &[]
    }
    /// Consent statements shown verbatim; empty means no consent step.
    fn notice(&self) -> Vec<SignInText>;
    fn options(&self) -> Vec<SignInOption>;
    /// Runs one option with the field values. Dropping the task cancels it.
    /// Reports work saved during the run (for example a refreshed workspace) on
    /// `progress`, so the host can restart them even if the run is cancelled.
    fn run(
        &self,
        option: &str,
        values: Vec<(String, String)>,
        progress: UnboundedSender<RefreshStep>,
        window: &mut Window,
        cx: &mut App,
    ) -> Task<Result<SignInResult, SignInError>>;
    /// Tells the provider how tall the host's top strip is (titlebar inset), so
    /// a window it opens starts below that strip and the header row.
    fn set_top_inset(&self, _inset: f32) {}
    /// Tells the provider where the host page leaves free space around its
    /// window (a header, a side panel, a note). Called before every relayout.
    fn set_window_insets(&self, _insets: SignInInsets) {}
    /// Called on every render while waiting, so a provider window can follow
    /// the window size.
    fn layout_window(&self, _window: &Window) {}
    /// The option that takes pasted credentials ("Enter manually instead"),
    /// when the provider offers one.
    fn manual_option(&self) -> Option<String> {
        None
    }
    /// Numbered steps shown beside an option's form, when the provider has
    /// them (where to find the credentials).
    fn option_steps(&self, _option: &str) -> Vec<SignInText> {
        Vec::new()
    }
    /// A warning under an option's steps.
    fn option_warning(&self, _option: &str) -> Option<SignInText> {
        None
    }
    /// A step-by-step guide for an option's form (a web page), linked at the
    /// foot of its steps.
    fn option_guide(&self, _option: &str) -> Option<String> {
        None
    }
    /// A short "looks right" line for a field, when the value has the shape the
    /// provider expects. Never echoes the value.
    fn field_status(&self, _option: &str, _field: &str, _value: &str) -> Option<SignInText> {
        None
    }
    /// Deletes the stored secrets and the account row.
    fn sign_out(&self, ws: &WorkspaceKey, cx: &mut App) -> Task<Result<(), String>>;
}

/// Adds the ticked workspaces, reporting each row's progress. The provider
/// keeps whatever session it needs (for example a webview) alive and shows its
/// own UI when a workspace needs the user.
pub trait WorkspaceAdder: 'static {
    /// The user chose to skip the workspace that waits for them: stop waiting
    /// and go on with the next one.
    fn skip(&self) {}

    /// Refreshes added workspaces in the background, reporting each row's outcome.
    /// The default does nothing.
    fn refresh(
        &self,
        _ids: Vec<String>,
        _progress: UnboundedSender<RefreshStep>,
        _window: &mut Window,
        _cx: &mut App,
    ) {
    }

    fn add(
        &self,
        ids: Vec<String>,
        progress: UnboundedSender<AddStep>,
        window: &mut Window,
        cx: &mut App,
    ) -> Task<Result<Vec<Candidate>, SignInError>>;
}
