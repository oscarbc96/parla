//! The GPUI-free data of the sign-in contract: the options, fields, candidates,
//! errors, capabilities and progress steps a provider reports. The traits that
//! run a sign-in (and so take GPUI types) live in `sign_in_api`, which
//! re-exports everything here. Values typed into fields are never logged or
//! echoed.

use domain::ImageRef;
use settings::WorkspaceKey;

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

/// One input the user fills in for a sign-in option.
#[derive(Clone, Debug, PartialEq)]
pub struct SignInField {
    pub id: String,
    pub label: SignInText,
    /// Shown masked.
    pub secret: bool,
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
}

/// The outcome of refreshing an added workspace in the background.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RefreshOutcome {
    /// The workspace's credentials were refreshed; restart it with this key.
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
