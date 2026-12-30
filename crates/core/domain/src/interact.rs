//! Interactive content from apps: pressed controls, forms (dialogs) and app
//! shortcuts. Provider-neutral; the provider maps them to its own calls.

use std::sync::Arc;

use crate::calls::{CallOutput, Load, Loaded, ProviderCall};
use crate::ids::{ConversationId, MessageId};
use crate::model::ProviderError;
use crate::reduce::{Changed, Effect};
use crate::rich::{Block, ControlOption, ControlRef, EmojiRef, Inline, Style};
use crate::state::WorkspaceState;

/// What the user did to a control.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ControlInput {
    Press,
    Option(ControlOption),
    /// `YYYY-MM-DD`.
    Date(Arc<str>),
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct FormId(pub Arc<str>);

/// A dialog an app opened for the user.
#[derive(Clone, Debug, PartialEq)]
pub struct Form {
    pub id: FormId,
    pub title: Arc<str>,
    pub submit: Option<Arc<str>>,
    pub close: Option<Arc<str>>,
    pub fields: Vec<FormField>,
    pub app_name: Option<Arc<str>>,
    /// Names of the custom emoji the title, labels, hints and options write as
    /// `:name:` and that are shown as images ([`custom_emoji_inlines`]).
    pub custom_emoji: Vec<Arc<str>>,
    /// Those texts written with emoji turned off: shown as written, even when
    /// they hold a name of `custom_emoji`.
    pub literal_texts: Vec<Arc<str>>,
}

/// `text` with each `:name:` of `names` as a custom emoji; `None` when it has
/// none or is one of `literal`, so the caller draws the plain string.
pub fn custom_emoji_inlines(
    text: &str,
    names: &[Arc<str>],
    literal: &[Arc<str>],
) -> Option<Vec<Inline>> {
    if literal.iter().any(|l| &**l == text) {
        return None;
    }
    let plain = |s: &str| Inline::Text {
        text: s.into(),
        style: Style::default(),
    };
    let mut out = Vec::new();
    let (mut at, mut start) = (0, 0);
    while let Some(open) = text[at..].find(':').map(|p| at + p) {
        let found = names.iter().find(|n| {
            text[open + 1..]
                .strip_prefix(&***n)
                .is_some_and(|rest| rest.starts_with(':'))
        });
        let Some(name) = found else {
            at = open + 1;
            continue;
        };
        if start < open {
            out.push(plain(&text[start..open]));
        }
        out.push(Inline::Emoji(EmojiRef {
            shortcode: name.clone(),
            unicode: None,
            skin_tone: None,
        }));
        at = open + name.len() + 2;
        start = at;
    }
    if out.is_empty() {
        return None;
    }
    if start < text.len() {
        out.push(plain(&text[start..]));
    }
    Some(out)
}

#[derive(Clone, Debug, PartialEq)]
pub struct FormField {
    pub block_id: Arc<str>,
    pub action_id: Arc<str>,
    pub label: Arc<str>,
    pub optional: bool,
    pub hint: Option<Arc<str>>,
    pub kind: FormFieldKind,
}

#[derive(Clone, Debug, PartialEq)]
pub enum FormFieldKind {
    Text {
        multiline: bool,
        format: TextFormat,
        placeholder: Option<Arc<str>>,
        initial: Option<Arc<str>>,
    },
    Select {
        options: Vec<ControlOption>,
        /// `(index of its first option, heading)` per group of options.
        headings: Vec<(usize, Arc<str>)>,
        placeholder: Option<Arc<str>>,
        initial: Option<Arc<str>>,
    },
    MultiSelect {
        options: Vec<ControlOption>,
        headings: Vec<(usize, Arc<str>)>,
        placeholder: Option<Arc<str>>,
        initial: Vec<Arc<str>>,
    },
    Radio {
        options: Vec<ControlOption>,
        initial: Option<Arc<str>>,
    },
    Checkboxes {
        options: Vec<ControlOption>,
        initial: Vec<Arc<str>>,
    },
    Date {
        initial: Option<Arc<str>>,
    },
    /// `HH:MM`, 24 hours.
    Time {
        initial: Option<Arc<str>>,
    },
    /// People or conversations of the workspace.
    Pick {
        what: PickKind,
        multiple: bool,
        placeholder: Option<Arc<str>>,
        /// Ids.
        initial: Vec<Arc<str>>,
        /// Starts at the open conversation when there is no initial value.
        current: bool,
    },
    /// A field this client cannot show.
    Unsupported,
    /// Read-only text between inputs.
    Info(Vec<Block>),
}

/// What a text field expects.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum TextFormat {
    #[default]
    Plain,
    Email,
    Link,
    Number,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PickKind {
    Person,
    Conversation,
    Channel,
}

#[derive(Clone, Debug, PartialEq)]
pub struct FormValue {
    pub block_id: Arc<str>,
    pub action_id: Arc<str>,
    pub value: FormFieldValue,
}

#[derive(Clone, Debug, PartialEq)]
pub enum FormFieldValue {
    Text(Arc<str>),
    Option(ControlOption),
    Options(Vec<ControlOption>),
    /// `YYYY-MM-DD`.
    Date(Arc<str>),
    /// `HH:MM`.
    Time(Arc<str>),
    /// Ids of people or conversations; one for a single picker.
    Picked(Vec<Arc<str>>),
    Empty,
}

/// What the app answered to a submitted form.
#[derive(Clone, Debug, PartialEq)]
pub enum FormOutcome {
    Closed,
    /// `(block id, message)` per field.
    Errors(Vec<(Arc<str>, Arc<str>)>),
    Replaced(Form),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ShortcutScope {
    Message,
    Global,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AppShortcut {
    pub id: Arc<str>,
    pub app_id: Arc<str>,
    pub app_name: Arc<str>,
    pub name: Arc<str>,
    pub description: Option<Arc<str>>,
    pub scope: ShortcutScope,
}

/// Which interaction failed last, until dismissed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InteractFailure {
    Press,
    Submit,
    Run,
}

/// The open form (at most one), the app shortcuts and the last failure.
#[derive(Clone, Debug, Default)]
pub struct InteractBook {
    pub form: Option<Form>,
    /// `(block id, message)` from the last submit.
    pub form_errors: Vec<(Arc<str>, Arc<str>)>,
    /// A submit is in flight.
    pub submitting: bool,
    /// Replaced wholesale on each load.
    pub shortcuts: Vec<AppShortcut>,
    pub failure: Option<InteractFailure>,
    /// The provider's own wording of the failure, when it brought one.
    pub failure_message: Option<i18n::LocalizedText>,
    /// The message whose control press failed, so it can be opened elsewhere.
    pub failed_press: Option<MessageId>,
    /// A control press or shortcut run is in flight. While it is, further
    /// presses and runs are dropped (one slot per workspace, so a double click
    /// reaches the app once); it clears when the call finishes, either way.
    pub pending: bool,
}

/// A control press: dropped while another press or shortcut run is pending.
pub(crate) fn press(
    state: &mut WorkspaceState,
    message: MessageId,
    control: Arc<ControlRef>,
    input: ControlInput,
    fx: &mut Vec<Effect>,
) {
    if !state.caps.interactive_controls || state.interact.pending {
        return;
    }
    state.interact.pending = true;
    fx.push(Effect::Call(ProviderCall::PressControl {
        message,
        control,
        input,
    }));
    fx.push(Effect::Changed(Changed::Interact));
}

/// A shortcut run: dropped while another press or shortcut run is pending.
pub(crate) fn run_shortcut(
    state: &mut WorkspaceState,
    shortcut: Arc<AppShortcut>,
    conversation: ConversationId,
    message: Option<MessageId>,
    fx: &mut Vec<Effect>,
) {
    if !state.caps.app_shortcuts || state.interact.pending {
        return;
    }
    state.interact.pending = true;
    fx.push(Effect::Call(ProviderCall::RunShortcut {
        shortcut,
        conversation,
        message,
    }));
    fx.push(Effect::Changed(Changed::Interact));
}

pub(crate) fn opened(state: &mut WorkspaceState, f: Form, fx: &mut Vec<Effect>) {
    let b = &mut state.interact;
    b.form = Some(f);
    b.form_errors.clear();
    b.submitting = false;
    fx.push(Effect::Changed(Changed::Interact));
}

/// A same-id update replaces the open form; others are ignored.
pub(crate) fn updated(state: &mut WorkspaceState, f: Form, fx: &mut Vec<Effect>) {
    let b = &mut state.interact;
    if b.form.as_ref().is_some_and(|o| o.id == f.id) {
        b.form = Some(f);
        b.form_errors.clear();
        fx.push(Effect::Changed(Changed::Interact));
    }
}

pub(crate) fn close(state: &mut WorkspaceState, fx: &mut Vec<Effect>) {
    let b = &mut state.interact;
    if b.form.take().is_some() {
        b.form_errors.clear();
        b.submitting = false;
        fx.push(Effect::Changed(Changed::Interact));
    }
}

pub(crate) fn submit(state: &mut WorkspaceState, values: Vec<FormValue>, fx: &mut Vec<Effect>) {
    let b = &mut state.interact;
    let Some(form) = b.form.as_ref().filter(|_| !b.submitting) else {
        return;
    };
    b.submitting = true;
    b.failure = None;
    b.failure_message = None;
    fx.push(Effect::Call(ProviderCall::SubmitForm {
        form: form.id.clone(),
        values,
    }));
    fx.push(Effect::Changed(Changed::Interact));
}

pub(crate) fn dismiss_failure(state: &mut WorkspaceState, fx: &mut Vec<Effect>) {
    state.interact.failure_message = None;
    state.interact.failed_press = None;
    if state.interact.failure.take().is_some() {
        fx.push(Effect::Changed(Changed::Interact));
    }
}

pub(crate) fn request_shortcuts(state: &WorkspaceState, fx: &mut Vec<Effect>) {
    if state.caps.app_shortcuts {
        fx.push(Effect::Load(Load::AppShortcuts));
    }
}

pub(crate) fn handle_loaded(
    state: &mut WorkspaceState,
    r: &Result<Loaded, (Load, ProviderError)>,
    fx: &mut Vec<Effect>,
) {
    if let Ok(Loaded::AppShortcuts(list)) = r {
        state.interact.shortcuts = list.clone();
        fx.push(Effect::Changed(Changed::Interact));
    }
}

/// The provider's own wording of an error, when it has one.
fn localized(e: &ProviderError) -> Option<i18n::LocalizedText> {
    match e {
        ProviderError::Localized(t) => Some(t.clone()),
        _ => None,
    }
}

pub(crate) fn call_finished(
    state: &mut WorkspaceState,
    call: &ProviderCall,
    result: &Result<CallOutput, ProviderError>,
    fx: &mut Vec<Effect>,
) {
    let b = &mut state.interact;
    let failure = match call {
        ProviderCall::PressControl { message, .. } => {
            b.pending = false;
            b.failed_press = result.is_err().then(|| message.clone());
            InteractFailure::Press
        }
        ProviderCall::RunShortcut { .. } => {
            b.pending = false;
            InteractFailure::Run
        }
        ProviderCall::SubmitForm { form, .. } => {
            b.submitting = false;
            // A late answer for a form no longer open changes nothing.
            if b.form.as_ref().is_none_or(|f| &f.id != form) {
                return;
            }
            match result {
                Ok(CallOutput::Form(FormOutcome::Closed)) => {
                    b.form = None;
                    b.form_errors.clear();
                }
                Ok(CallOutput::Form(FormOutcome::Errors(e))) => b.form_errors = e.clone(),
                Ok(CallOutput::Form(FormOutcome::Replaced(f))) => {
                    b.form = Some(f.clone());
                    b.form_errors.clear();
                }
                Ok(_) => {}
                Err(e) => {
                    b.failure = Some(InteractFailure::Submit);
                    b.failure_message = localized(e);
                }
            }
            fx.push(Effect::Changed(Changed::Interact));
            return;
        }
        _ => return,
    };
    if let Err(e) = result {
        b.failure = Some(failure);
        b.failure_message = localized(e);
    }
    fx.push(Effect::Changed(Changed::Interact));
}
