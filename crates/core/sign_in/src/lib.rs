//! The GPUI-free data of the sign-in contract: the options, fields, candidates,
//! errors, capabilities and progress steps a provider reports, and the traits
//! that run a sign-in ([`SignIn`], [`WorkspaceAdder`]). They talk to the host
//! through the neutral interface in [`host`], so a provider never compiles the
//! UI toolkit; `sign_in_api` has the GPUI adapter. Values typed into fields are
//! never logged or echoed.

pub mod host;
pub mod keychain;
pub mod picker;
pub mod web;

use std::rc::Rc;

use domain::ImageRef;
use futures::channel::mpsc::{UnboundedReceiver, UnboundedSender};
use settings::WorkspaceKey;

#[cfg(feature = "tokio")]
pub use host::AbortOnDrop;
pub use host::ready as host_ready;
pub use host::{
    HostTask, HostWindow, LocalizerSource, OVERLAY_BAR_HEIGHT, Rect, SignInHost, overlay_bounds,
    overlay_top,
};
pub use keychain::{ImmediateKeychain, Keychain, KeychainError};
pub use web::{
    CookieHeader, CookieSnapshot, EvalOutcome, UrlOpener, WebCookie, WebHandle, WebPolicy,
    WebSignIn, WebViewSetup, webkit_bridge_script,
};

/// Extra space the host page keeps free around a provider window, beyond the
/// browser bar: the first-run header above it, the side panel to its left and
/// the note under it.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct SignInInsets {
    pub top: f32,
    pub left: f32,
    pub bottom: f32,
}

/// Text a provider shows on the sign-in screen: catalog text rendered in the
/// current language on every frame, or a literal (names, test text).
#[derive(Clone, Debug, PartialEq)]
pub enum SignInText {
    Plain(String),
    Localized(i18n::LocalizedText),
}

impl SignInText {
    /// The text in the language of `l`.
    pub fn resolve(&self, l: &i18n::Localizer) -> String {
        match self {
            SignInText::Plain(s) => s.clone(),
            SignInText::Localized(t) => l.text(t).into_owned(),
        }
    }
}

impl SignInText {
    /// "Sign-in was interrupted.": the generic failure a host shows for an
    /// outcome it has no specific text for (core `i18n` catalog).
    pub fn interrupted() -> Self {
        i18n::LocalizedText::new("i18n", "signin-error-interrupted").into()
    }

    /// "This way of signing in is not available.": the option or provider
    /// cannot be used (core `i18n` catalog).
    pub fn unavailable() -> Self {
        i18n::LocalizedText::new("i18n", "signin-error-unavailable").into()
    }

    /// "The session has expired.": a refresh that needs the user again (core
    /// `i18n` catalog).
    pub fn expired() -> Self {
        i18n::LocalizedText::new("i18n", "signin-error-expired").into()
    }

    /// "No workspace could be verified.": every candidate of a run failed
    /// verification (core `i18n` catalog).
    pub fn no_workspace() -> Self {
        i18n::LocalizedText::new("i18n", "signin-error-no-workspace").into()
    }
}

/// The candidates of a finished run that a host may offer: only the verified
/// (`ready`) ones. A run that verified none is a failure, never a success.
pub fn ready_candidates(found: Vec<Candidate>) -> Result<Vec<Candidate>, SignInText> {
    let ready: Vec<Candidate> = found.into_iter().filter(|c| c.ready).collect();
    if ready.is_empty() {
        Err(SignInText::no_workspace())
    } else {
        Ok(ready)
    }
}

impl From<i18n::LocalizedText> for SignInText {
    fn from(t: i18n::LocalizedText) -> Self {
        SignInText::Localized(t)
    }
}

impl From<String> for SignInText {
    fn from(s: String) -> Self {
        SignInText::Plain(s)
    }
}

impl From<&str> for SignInText {
    fn from(s: &str) -> Self {
        SignInText::Plain(s.to_string())
    }
}

/// What a sign-in field holds. It picks the keyboard and whether the field is
/// masked (only `Secret` is).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SignInFieldKind {
    /// Free text.
    Text,
    /// A web or server address.
    Url,
    /// An email address.
    Email,
    /// A password, token or cookie: shown masked.
    Secret,
}

/// One input the user fills in for a sign-in option.
#[derive(Clone, Debug, PartialEq)]
pub struct SignInField {
    pub id: String,
    pub label: SignInText,
    pub kind: SignInFieldKind,
}

/// One way to sign in, as a button (and a form when it has fields).
#[derive(Clone, Debug, PartialEq)]
pub struct SignInOption {
    pub id: String,
    pub label: SignInText,
    pub fields: Vec<SignInField>,
    /// Instructions shown above the fields.
    pub help: Option<SignInText>,
    /// Text the "Copy" button puts on the clipboard (a console snippet).
    pub copy: Option<String>,
}

/// A workspace found by a sign-in. `ready` is true once its credentials were
/// verified and saved.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Candidate {
    pub key: WorkspaceKey,
    pub name: String,
    pub ready: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub enum SignInError {
    /// The option cannot work here: show `reason` and open another option.
    SwitchTo { option: String, reason: SignInText },
    /// Plain failure; the message never contains a secret.
    Failed(SignInText),
}

/// What a provider can do, shown as chips on its card in the provider picker.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Capability {
    Messages,
    Threads,
    LiveCalls,
    Calls,
    Files,
}

impl Capability {
    /// The stable id: the key a mobile app or a plugin sees.
    pub fn id(self) -> &'static str {
        match self {
            Capability::Messages => "messages",
            Capability::Threads => "threads",
            Capability::LiveCalls => "live-calls",
            Capability::Calls => "calls",
            Capability::Files => "files",
        }
    }

    /// The chip label on a provider card, in the language of `l` (catalog
    /// ids `signin-capability-<id>` in the core `i18n` catalog).
    pub fn label(self, l: &i18n::Localizer) -> String {
        let id = match self {
            Capability::Messages => "signin-capability-messages",
            Capability::Threads => "signin-capability-threads",
            Capability::LiveCalls => "signin-capability-live-calls",
            Capability::Calls => "signin-capability-calls",
            Capability::Files => "signin-capability-files",
        };
        l.format("i18n", id, None).into_owned()
    }
}

/// A service on the roadmap: shown on the provider picker, never selectable.
/// Neutral data shared by every app, so the list lives here once.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PlannedService {
    /// A stable id, never shown (also the suffix of its description id).
    pub id: &'static str,
    /// The brand name, shown as is.
    pub name: &'static str,
}

impl PlannedService {
    /// The line under the name, in the language of `l` (catalog id
    /// `signin-planned-<id>-description` in the core `i18n` catalog).
    pub fn description(&self, l: &i18n::Localizer) -> String {
        l.format(
            "i18n",
            &format!("signin-planned-{}-description", self.id),
            None,
        )
        .into_owned()
    }
}

/// Services on the roadmap, in display order.
pub const PLANNED_SERVICES: &[PlannedService] = &[
    PlannedService {
        id: "teams",
        name: "Microsoft Teams",
    },
    PlannedService {
        id: "google-chat",
        name: "Google Chat",
    },
    PlannedService {
        id: "mattermost",
        name: "Mattermost",
    },
    PlannedService {
        id: "matrix",
        name: "Matrix",
    },
    PlannedService {
        id: "discord",
        name: "Discord",
    },
];

/// Two letters for a provider tile (`Parla Server` is `PS`, `Example` is `Ex`).
pub fn provider_initials(name: &str) -> String {
    let mut words = name.split_whitespace();
    match (words.next(), words.next()) {
        (Some(a), Some(b)) => a.chars().take(1).chain(b.chars().take(1)).collect(),
        (Some(a), None) => {
            let mut c = a.chars();
            let first: String = c.next().into_iter().collect();
            let second: String = c
                .next()
                .map(|c| c.to_lowercase().collect())
                .unwrap_or_default();
            first + &second
        }
        _ => String::new(),
    }
}

/// One workspace the signed-in session can add.
#[derive(Clone, Debug, PartialEq)]
pub struct WorkspaceChoice {
    /// Provider workspace id (never a secret).
    pub id: String,
    pub name: String,
    /// Subdomain, shown under the name.
    pub domain: String,
    pub icon: Option<ImageRef>,
    pub sso: bool,
    pub two_factor: bool,
    pub signed_out: bool,
    /// Already in Parla: shown disabled with "Added".
    pub added: bool,
    /// Already in Parla and its credentials were just refreshed by this sign-in:
    /// shown as "Updated".
    pub updated: bool,
    /// This added workspace is being refreshed in the hidden sign-in session.
    pub updating: bool,
    /// Refreshing this added workspace failed.
    pub update_error: bool,
    /// The session needs the user to sign in to this workspace (SSO or two-factor):
    /// shown with the needs-user state and tickable, so the add runs its capture
    /// with the webview shown for that workspace.
    pub needs_sign_in: bool,
}

/// Where adding one workspace stands.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum AddState {
    #[default]
    Waiting,
    SigningIn,
    Done,
    NeedsUser,
    Failed,
    /// The user chose to skip this workspace.
    Skipped,
}

/// Per-row progress reported by a [`WorkspaceAdder`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AddStep {
    pub id: String,
    pub state: AddState,
    /// With [`AddState::Done`]: the workspace whose sign-in was stored. Like
    /// [`RefreshOutcome::Updated`], it counts only once this step was taken.
    pub saved: Option<WorkspaceKey>,
}

/// The outcome of refreshing an added workspace in the background.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RefreshOutcome {
    /// The workspace's credentials were refreshed; restart it with this key.
    /// They stay stored only when this step was taken (see [`WorkspaceAdder`]).
    Updated(WorkspaceKey),
    /// The user must sign in to this workspace again.
    NeedsUser,
    /// Refreshing failed.
    Failed,
}

/// Progress reported while refreshing an added workspace.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RefreshStep {
    pub id: String,
    pub outcome: RefreshOutcome,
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
    /// The page that signs the person in is on another host than the address
    /// they typed: nothing was opened yet, and nothing is until they agree.
    ConfirmHost(HostConfirm),
}

/// What a confirmed sign-in runs.
pub type Proceed = Box<dyn FnOnce() -> HostTask<Result<SignInResult, SignInError>>>;

/// A sign-in that stopped before it opened a page on a host the person did not
/// type. Dropping it ends the sign-in.
pub struct HostConfirm {
    /// The host of the typed address, in ASCII (punycode) form.
    pub typed: String,
    /// The host that signs the person in, in the same form, so a look-alike
    /// name shows.
    pub host: String,
    /// Opens the page and finishes the sign-in.
    pub proceed: Proceed,
}

/// The mark a provider's picker card shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ProviderLogo {
    /// Parla's own mark, drawn in the theme's colours.
    Parla,
    /// The provider's official logo as SVG, shipped in the provider's crate.
    /// It identifies that provider and nothing else.
    Svg(&'static [u8]),
}

/// What a provider offers on the sign-in screen.
pub trait SignIn: 'static {
    fn provider_name(&self) -> String;
    /// One line about the provider, under its name on the picker (catalog
    /// text, so it follows the interface language). `None` shows the name only.
    fn provider_description(&self) -> Option<SignInText> {
        None
    }
    /// The mark on its picker card. `None` shows the name's initials.
    fn provider_logo(&self) -> Option<ProviderLogo> {
        None
    }
    /// What the provider can do, shown as chips on its picker card.
    fn provider_capabilities(&self) -> &'static [Capability] {
        &[]
    }
    /// Consent statements shown verbatim; empty means no consent step.
    fn notice(&self) -> Vec<SignInText>;
    fn options(&self) -> Vec<SignInOption>;
    /// Runs one option with the field values. Takes what it needs from `host`
    /// before returning; the returned task must not hold it. Dropping the
    /// task cancels the run. Reports work saved during the run (for example a
    /// refreshed workspace) on `progress`, so the host can restart them even if
    /// the run is cancelled. A sign-in saved while the run can still be cancelled
    /// follows the rule of [`WorkspaceAdder`]: it stays stored only when
    /// `progress` took its step, so the host ends a run with [`stop_steps`].
    fn run(
        &self,
        option: &str,
        values: Vec<(String, String)>,
        progress: UnboundedSender<RefreshStep>,
        host: &dyn SignInHost,
    ) -> HostTask<Result<SignInResult, SignInError>>;
    /// Tells the provider how tall the host's top strip is (titlebar inset), so
    /// a window it opens starts below that strip and the header row.
    fn set_top_inset(&self, _inset: f32) {}
    /// Tells the provider where the host page leaves free space around its
    /// window (a header, a side panel, a note). Called before every relayout.
    fn set_window_insets(&self, _insets: SignInInsets) {}
    /// Called on every render while waiting, so a provider window can follow
    /// the window size.
    fn layout_window(&self, _window: &dyn HostWindow) {}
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
    fn sign_out(&self, ws: &WorkspaceKey) -> HostTask<Result<(), String>>;
}

/// Adds the ticked workspaces, reporting each row's progress. The provider
/// keeps whatever session it needs (for example a webview) alive and shows its
/// own UI when a workspace needs the user.
///
/// One rule holds when a run is cancelled: a sign-in stays stored only when
/// its step was taken by `progress`. The host cancels by closing the receiver
/// and draining it ([`stop_steps`]), then it drops the task. Every step it
/// drained counts, so it restarts the workspaces that were already open. Work
/// the provider left running cannot report any more: it stores nothing, or it
/// puts back what was stored before. So an open session never runs on a sign-in
/// that is no longer the stored one.
pub trait WorkspaceAdder: 'static {
    /// The user chose to skip the workspace that waits for them: stop waiting
    /// and go on with the next one.
    fn skip(&self) {}

    /// Refreshes added workspaces in the background, reporting each row's
    /// outcome. The host drives the task; to stop it, it closes `progress` and
    /// drops the task (see the rule above). The default does nothing.
    fn refresh(
        &self,
        _ids: Vec<String>,
        _progress: UnboundedSender<RefreshStep>,
        _host: &dyn SignInHost,
    ) -> HostTask<()> {
        host::ready(())
    }

    /// Adds the workspaces, reporting each row's state. A stored one is
    /// reported with [`AddStep::saved`]; it is stopped like
    /// [`refresh`](Self::refresh).
    fn add(
        &self,
        ids: Vec<String>,
        progress: UnboundedSender<AddStep>,
        host: &dyn SignInHost,
    ) -> HostTask<Result<Vec<Candidate>, SignInError>>;
}

/// Ends a [`WorkspaceAdder`] run's reports: closes `steps` and returns the ones
/// already taken. After this no step can be sent, so the provider undoes a
/// sign-in it stores later.
pub fn stop_steps<T>(steps: &mut UnboundedReceiver<T>) -> Vec<T> {
    steps.close();
    let mut taken = Vec::new();
    loop {
        match steps.try_recv() {
            Ok(step) => taken.push(step),
            Err(e) if e.is_closed() => return taken,
            // A sender was let in before the close and is still storing its
            // step: it is there in a moment.
            Err(_) => std::thread::yield_now(),
        }
    }
}
