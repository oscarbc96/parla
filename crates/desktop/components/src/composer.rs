//! Multi-line message composer: a [`TextInput`] (IME, selection, undo) plus send,
//! newline, edit-last and cancel actions.

use domain::{
    Capabilities, ComposedText, ConversationId, DeliveryState, EmojiRef, Inline, Member, MessageId,
    MessageTs, MessageWindow, SlashError, UserId, parse_slash,
};
use gpui::AnimationExt as _;
use gpui::{
    AnyElement, App, Context, Entity, EventEmitter, FocusHandle, Focusable, IntoElement,
    KeyBinding, Pixels, Render, SharedString, Subscription, Window, actions, div, prelude::*,
};
use std::rc::Rc;
use themes::{ActiveTheme, metrics};

use crate::completion::{Completion, CompletionKind, detect};
use crate::files::{StagedFile, StagedState};
use crate::format_toolbar::{Format, format_edit};
use crate::gif_picker::{
    GifItem, GifPickMode, GifPicked, GifPicker as GifPickerView, GifPickerDismissed,
};
use crate::keys::binding;
use crate::live_format::StyleKind;
use crate::motion::{self, Slide};
use crate::send_later::SendLaterRow;
use crate::slash_menu::{self, SlashEntry};
use crate::text_input::{TextInput, TextInputEvent};
use crate::timeline::TimelineEvent;
use crate::upload::{Refusal, refusals_text};
use i18n::{Localizer, Translate as _};

mod links;
mod recorder;

pub use links::{
    LinkAt, LinkEdit, LinkError, LinkForm, clipboard_url, form_for, link_at, paste_link, save,
    target_ok, validate,
};

actions!(
    composer,
    [
        Send,
        PlainEnter,
        Newline,
        EditLast,
        Cancel,
        ToggleBroadcast,
        Paste,
        AcceptCompletion,
        FocusPrevious,
        Bold,
        Italic,
        Underline,
        Strike,
        Code,
        CodeBlock,
        Quote,
        BulletList,
        NumberedList,
        Link,
        SendLater,
        GifPicker,
        OpenInEditor
    ]
);

/// Rows shown by a picker.
const MAX_ITEMS: usize = 8;

/// Why the last attach failed; rendered at paint time so a language switch applies.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Notice {
    Refused(Vec<Refusal>),
    PasteFailed(String),
    /// No filesystem to write the pasted image to (the browser app).
    PasteUnsupported,
    /// A paste over the snippet cap; it waits in `Composer::oversized`.
    PasteTooLarge,
    /// "Open in editor" could not write the draft or start the editor.
    EditorFailed(String),
    /// Send later with files staged in memory: they cannot wait for a schedule.
    SendLaterFiles,
}

impl Notice {
    fn text(&self, l: &Localizer) -> String {
        match self {
            Self::Refused(r) => refusals_text(r, l),
            Self::PasteFailed(e) => t!(l, "composer-paste-failed", error = e).into_owned(),
            Self::PasteUnsupported => t!(l, "composer-paste-unsupported").into_owned(),
            Self::EditorFailed(e) => t!(l, "composer-editor-failed", error = e).into_owned(),
            Self::SendLaterFiles => t!(l, "composer-send-later-files").into_owned(),
            Self::PasteTooLarge => t!(
                l,
                "snippet-too-large",
                size = crate::files::format_size(crate::snippet::MAX_SNIPPET_BYTES as u64, l)
            )
            .into_owned(),
        }
    }
}

/// Why the last slash command did not run; rendered at paint time so a language switch applies.
#[derive(Clone, Debug, PartialEq, Eq)]
enum SlashNotice {
    /// Not a built-in command, or one the provider cannot do.
    Unsupported(String),
    /// A known command with bad arguments.
    Usage(String),
    /// A `@name` or `#name` the workspace does not know.
    UnknownName(String),
    /// A channel command typed in a conversation that is not one.
    NotHere(String),
    /// A command that has no thread form, typed in a thread's composer.
    NotInThread(String),
    /// A repeating reminder the provider cannot keep.
    RemindRepeat,
    /// A reminder for someone else the provider cannot send.
    RemindOthers,
    /// An app command whose app did not answer in time.
    AppNoAnswer(String),
    /// An app command the provider could not run: the command and the reason.
    AppFailed(String, String),
    /// A plugin's command ended in an error.
    PluginFailed {
        plugin: String,
        name: String,
        error: String,
    },
    /// The arguments of a plugin's command are longer than it takes.
    PluginArgsTooLong(String),
}

/// The open slash menu.
struct SlashState {
    items: Vec<SlashEntry>,
    selected: usize,
}

/// The open Send later menu.
struct SendLaterState {
    choices: Vec<crate::send_later::SendChoice>,
    selected: usize,
    /// The date and time fields, once "Custom..." was chosen.
    custom: Option<CustomFields>,
}

struct CustomFields {
    date: Entity<TextInput>,
    time: Entity<TextInput>,
    /// The month the calendar draws: the year and month of the picked day.
    view: (i16, i8),
    _subs: Vec<Subscription>,
}

/// The link editor popover: the Text and URL fields of a link being added or edited.
struct LinkEditor {
    text: Entity<TextInput>,
    url: Entity<TextInput>,
    /// What the saved link replaces: the selection (or the link) when the editor opened.
    target: std::ops::Range<usize>,
    editing_existing: bool,
    /// The link being edited, for a bare link to follow its new URL.
    prior: Option<LinkAt>,
    /// Keeps the editor's keys and focus together; Tab and Shift-Tab wrap inside it.
    focus: FocusHandle,
    /// The URL field holds an address that can be saved (kept by the field's observer, so a
    /// redraw validates nothing).
    valid: bool,
    /// The message under the URL field.
    error: Option<LinkError>,
    /// A save was tried: an empty URL now shows its message.
    attempted: bool,
    strings: LinkStrings,
    _subs: Vec<Subscription>,
}

/// The editor's visible text, built when it opens (never per frame).
struct LinkStrings {
    title: SharedString,
    text: SharedString,
    url: SharedString,
    save: SharedString,
    cancel: SharedString,
    empty: SharedString,
    invalid: SharedString,
}

/// The card on the link under the caret: its URL and the four actions' labels.
struct LinkCard {
    at: LinkAt,
    url: SharedString,
    label: SharedString,
    edit: SharedString,
    copy: SharedString,
    remove: SharedString,
    open: SharedString,
}

/// The draft while it is out in the user's editor ("Open in editor").
struct ExternalEdit {
    /// Removed (with its folder) when the session ends.
    file: crate::external_editor::DraftFile,
    /// The draft as it was, for Cancel.
    original: ComposedText,
    /// The text the read-only composer shows meanwhile.
    shown: SharedString,
    /// Text of another composer joined ahead of the file's
    /// ([`Composer::take_join`]).
    joined: Option<Joined>,
    /// The editor's program name; `None` for the system's default app.
    name: Option<SharedString>,
    /// Waits for the editor to exit, or takes the watched file's saves.
    _task: gpui::Task<()>,
    /// The default app's file watch (stops on drop).
    _watch: Option<crate::external_editor::FileWatch>,
    /// Resolves when the editor process exits (Wait mode only). Shared so a
    /// session that outlives its composer's conversation keeps listening.
    exit: Option<futures::future::Shared<futures::channel::oneshot::Receiver<()>>>,
}

impl ExternalEdit {
    /// The file's text as the draft takes it back; `None` when it cannot be
    /// read (deleted, not UTF-8).
    fn saved(&self) -> Option<String> {
        saved_text(&self.file, &self.original.text)
    }

    /// The file's text as last taken into the composer.
    fn seen(&self) -> &str {
        self.joined.as_ref().map_or(&self.shown, |j| &j.file)
    }

    /// The draft once the file holds `saved`, which is not what was last
    /// taken from it.
    fn taken(&self, saved: &str) -> ComposedText {
        taken(self.joined.as_ref(), saved, &self.original)
    }
}

/// Another composer's text, taken while the draft was out in an editor; the
/// file does not hold it.
struct Joined {
    /// Goes before what the editor saves.
    head: ComposedText,
    /// Goes after it.
    tail: ComposedText,
    /// The file's text as last taken into the composer.
    file: String,
    /// The file's text when `head` took its place instead of going before it
    /// (the other composer changed an untouched draft).
    replaced: Option<String>,
}

/// The draft a file holding `saved` stands for. Text that was replaced stays
/// replaced; once the editor changes it, both texts are kept.
fn taken(joined: Option<&Joined>, saved: &str, original: &ComposedText) -> ComposedText {
    let tail = || {
        if saved == &*original.text {
            original.clone()
        } else {
            ComposedText::plain(saved)
        }
    };
    match joined {
        Some(j) if j.replaced.as_deref() == Some(saved) => around(j, None),
        Some(j) => around(j, Some(tail())),
        None => tail(),
    }
}

/// `middle`, the editor's part, between the joined texts.
fn around(j: &Joined, middle: Option<ComposedText>) -> ComposedText {
    let head = match middle {
        Some(middle) => after(Some(&j.head), middle),
        None => j.head.clone(),
    };
    after(Some(&head), j.tail.clone())
}

/// `head`, a blank line, then `tail`; only one when the other is blank.
fn after(head: Option<&ComposedText>, tail: ComposedText) -> ComposedText {
    let Some(head) = head.filter(|h| !blank_draft(h)) else {
        return tail;
    };
    if blank_draft(&tail) {
        return head.clone();
    }
    let shift = head.text.len() + 2;
    let mut spans = head.spans.clone();
    spans.extend(tail.spans.into_iter().map(|mut s| {
        s.range = s.range.start + shift..s.range.end + shift;
        s
    }));
    ComposedText::new(&format!("{}\n\n{}", head.text, tail.text), spans)
}

fn saved_text(file: &crate::external_editor::DraftFile, original: &str) -> Option<String> {
    let t = file.read().ok()?;
    Some(crate::external_editor::returned_text(t, original))
}

/// What is left of an editor session after its composer let go of it: the
/// file (removed on drop) and the text that was written to it. No task and no
/// watch: the composer's own listeners ended with the session.
struct ParkedEdit {
    file: crate::external_editor::DraftFile,
    original: ComposedText,
    /// What was written to the file.
    shown: SharedString,
    joined: Option<Joined>,
    /// The file already differed from `shown` when the composer let go.
    changed: bool,
}

impl ParkedEdit {
    /// The editor's text when it differs from the draft the host stored
    /// (`baseline`) and the editor changed the file, now or before the
    /// composer let go (a revert to the original counts, with its mentions
    /// and emoji kept as units).
    fn edited(&self, baseline: &ComposedText) -> Option<ComposedText> {
        let saved = saved_text(&self.file, &self.original.text)?;
        if !self.changed && saved == *self.shown {
            return None;
        }
        let result = taken(self.joined.as_ref(), &saved, &self.original);
        (result.text != baseline.text).then_some(result)
    }
}

/// A long paste held back from the draft while the user chooses what to do with it.
struct SnippetOffer {
    /// The draft (conversation, thread) the paste was made in; the snippet goes only there.
    key: (ConversationId, Option<MessageTs>),
    text: String,
    lines: usize,
    title: Entity<TextInput>,
    /// Type-to-filter field of the language list.
    filter: Entity<TextInput>,
    _filter_sub: Subscription,
    /// Tracks the panel: Enter shares the snippet only while the focus is inside it.
    focus: FocusHandle,
    language: &'static crate::snippet::Language,
    /// The language is the guess, not the user's choice.
    auto: bool,
    /// The language list is open.
    menu_open: bool,
    /// Highlighted row of the open list (an index into the filtered languages).
    selected: usize,
    /// The filter text the highlight was set for.
    filter_text: String,
    /// The preview's options (board's snippet dialog): wrap long lines, and
    /// number them.
    wrap: bool,
    numbers: bool,
    /// Attach the paste as a plain text file instead of a snippet.
    as_file: bool,
}

/// File name of a paste too large for a snippet, attached as a text file instead.
const OVERSIZED_PASTE_NAME: &str = "paste.txt";

/// An option of the snippet dialog.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SnippetOption {
    /// Wrap long lines in the preview.
    Wrap,
    /// Number the preview's lines.
    Numbers,
    /// Attach the paste as a plain text file, not a snippet.
    AsFile,
}

/// A snippet to stage: uploaded under `name` as `text`, with `language` (a provider-neutral
/// id such as `rust`) as its syntax hint.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NewSnippet {
    pub name: String,
    pub language: String,
    pub text: String,
    /// Upload as an ordinary text file, not a snippet (a paste over
    /// [`crate::snippet::MAX_SNIPPET_BYTES`]); `language` is then ignored.
    pub as_file: bool,
}

/// Key context of the composer view.
pub const KEY_CONTEXT: &str = "Composer";

/// Extra key context while the send key setting is Cmd-Enter (`send_key`).
const CMD_ENTER_CONTEXT: &str = "send_cmd_enter";

/// The key context entry naming the composer (by entity) a control belongs to.
const SCOPE_KEY: &str = "composer_scope";

/// Most tab stops the composer walks when it wraps the focus (a bound, not a limit).
const MAX_TAB_STOPS: usize = 256;

/// Extra key context on the composer's own buttons and check box while one has
/// the keyboard: Enter then activates the control instead of sending the draft.
pub(crate) const BUTTON_CONTEXT: &str = "ComposerButton";

/// Enter on a focused control of the composer reaches its own key handler
/// instead of sending: deeper than the Composer bindings (these and the keymap's).
pub(crate) fn bind_focus_keys(cx: &mut App) {
    cx.bind_keys([KeyBinding::new(
        "enter",
        gpui::NoAction,
        Some(BUTTON_CONTEXT),
    )]);
}

/// Registers the default composer key bindings.
pub fn init(cx: &mut App) {
    bind_focus_keys(cx);
    let not_cmd = format!("!{CMD_ENTER_CONTEXT}");
    let enter_sends = [KEY_CONTEXT, "&&", not_cmd.as_str()].join(" ");
    let cmd_enter_sends = [KEY_CONTEXT, "&&", CMD_ENTER_CONTEXT].join(" ");
    let mod_key = if cfg!(target_os = "macos") {
        "cmd"
    } else {
        "ctrl"
    };
    let keys = [
        KeyBinding::new("enter", Send, Some(&enter_sends)),
        KeyBinding::new("enter", PlainEnter, Some(&cmd_enter_sends)),
        binding(
            &format!("{mod_key}-enter"),
            Send,
            Some(&cmd_enter_sends),
            cx,
        ),
        KeyBinding::new("shift-enter", Newline, Some(KEY_CONTEXT)),
        KeyBinding::new("up", EditLast, Some(KEY_CONTEXT)),
        KeyBinding::new("escape", Cancel, Some(KEY_CONTEXT)),
        KeyBinding::new("tab", AcceptCompletion, Some(KEY_CONTEXT)),
        KeyBinding::new("shift-tab", FocusPrevious, Some(KEY_CONTEXT)),
        KeyBinding::new("cmd-v", Paste, Some(KEY_CONTEXT)),
        KeyBinding::new("ctrl-v", Paste, Some(KEY_CONTEXT)),
    ];
    cx.bind_keys(keys);
    let m = if cfg!(target_os = "macos") {
        "cmd"
    } else {
        "ctrl"
    };
    let format_keys = [
        binding(&format!("{m}-b"), Bold, Some(KEY_CONTEXT), cx),
        binding(&format!("{m}-i"), Italic, Some(KEY_CONTEXT), cx),
        binding(&format!("{m}-u"), Underline, Some(KEY_CONTEXT), cx),
        binding(&format!("{m}-shift-x"), Strike, Some(KEY_CONTEXT), cx),
        binding(&format!("{m}-e"), Code, Some(KEY_CONTEXT), cx),
        binding(
            &format!("{m}-alt-shift-c"),
            CodeBlock,
            Some(KEY_CONTEXT),
            cx,
        ),
        binding(&format!("{m}-shift-9"), Quote, Some(KEY_CONTEXT), cx),
        binding(&format!("{m}-shift-8"), BulletList, Some(KEY_CONTEXT), cx),
        binding(&format!("{m}-shift-7"), NumberedList, Some(KEY_CONTEXT), cx),
        binding(&format!("{m}-shift-u"), Link, Some(KEY_CONTEXT), cx),
        binding(&format!("{m}-shift-g"), GifPicker, Some(KEY_CONTEXT), cx),
    ];
    cx.bind_keys(format_keys);
}

/// What the composer needs from the session, so `components` does not depend on `parla`.
pub trait ComposerSource {
    fn window(&self, c: &ConversationId) -> Option<&MessageWindow>;
    fn self_user(&self) -> Option<&UserId>;
    fn capabilities(&self) -> &Capabilities;
    /// The workspace session ended: the composer is read-only until the user
    /// signs in again.
    fn read_only(&self) -> bool {
        false
    }
    /// The user's last delivered reply in the thread under `root` (its id and
    /// markup), for Up in the thread composer. See [`last_own_reply`].
    fn last_own_reply(&self, _root: &MessageId) -> Option<(MessageId, String)> {
        None
    }
    /// A composer let go of an editor session still open for the draft (`c`,
    /// `thread`). The returned token goes back with the session's result: the
    /// host keeps one session per draft, the newest.
    fn park_editor(
        &mut self,
        _c: &ConversationId,
        _thread: Option<&MessageTs>,
        _cx: &mut App,
    ) -> u64 {
        0
    }
    /// The parked editor session `park` for the draft (`c`, `thread`) ended
    /// with `text`. `baseline` is what the host stored when the composer
    /// left. The host hands it to every composer showing that draft, which
    /// take it only while they still show `baseline`; with none shown the
    /// stored draft takes it while it is still `baseline`.
    fn late_editor_draft(
        &mut self,
        _c: ConversationId,
        _thread: Option<MessageTs>,
        _park: u64,
        _baseline: ComposedText,
        _text: ComposedText,
        _cx: &mut App,
    ) {
    }
    /// The parked editor session `park` ended without a result for the draft
    /// (nothing changed): the host forgets it.
    fn unpark_editor(
        &mut self,
        _c: &ConversationId,
        _thread: Option<&MessageTs>,
        _park: u64,
        _cx: &mut App,
    ) {
    }
    /// The app is quitting with an editor still open for a draft that was
    /// left: stores `text` under the same rule as the stored draft above. The
    /// task resolves once the store has it (quit awaits it).
    fn late_editor_store(
        &mut self,
        _c: ConversationId,
        _thread: Option<MessageTs>,
        _park: u64,
        _baseline: ComposedText,
        _text: ComposedText,
        _cx: &mut Context<Self>,
    ) -> gpui::Task<()>
    where
        Self: Sized,
    {
        gpui::Task::ready(())
    }
    /// The user is not in channel `c` yet: the composer offers Join in place
    /// of the input, and sending waits for it.
    fn must_join(&self, _c: &ConversationId) -> bool {
        false
    }
    /// Joins channel `c` (the composer's Join).
    fn join_conversation(&mut self, _c: ConversationId, _cx: &mut App) {}
    /// A join of channel `c` is on its way: Join waits for it.
    fn joining(&self, _c: &ConversationId) -> bool {
        false
    }
    /// Uploads can start now (online, session signed in). When not, Send keeps the draft.
    fn can_upload(&self) -> bool {
        true
    }
    /// Whether [`Self::take_restored_text`] has text to hand back; override both together.
    /// Every render asks this first, because updating the session while drawing makes the
    /// next frame rebuild every view that read it.
    fn has_restored_text(&self, _c: &ConversationId, _thread: Option<&MessageTs>) -> bool {
        false
    }
    /// Comment text of a removed failed upload, handed back once to go into the draft again.
    fn take_restored_text(
        &mut self,
        _c: &ConversationId,
        _thread: Option<&MessageTs>,
    ) -> Option<String> {
        None
    }
    /// Files attached to the draft of `c` (or of its thread `thread`), oldest first.
    fn staged(&self, _c: &ConversationId, _thread: Option<&MessageTs>) -> Vec<StagedFile> {
        Vec::new()
    }
    /// The session can stage snippets ([`Self::stage_snippet`]); when not, a long paste is
    /// plain text.
    fn supports_snippets(&self) -> bool {
        false
    }
    /// Attaches a snippet to the draft as a text file. Nothing is uploaded until
    /// [`Self::send_staged`].
    fn stage_snippet(
        &mut self,
        _c: ConversationId,
        _thread: Option<MessageTs>,
        _snippet: NewSnippet,
        _cx: &mut App,
    ) {
    }
    /// Attaches local files to the draft. Nothing is uploaded until [`Self::send_staged`].
    fn stage(
        &mut self,
        _c: ConversationId,
        _thread: Option<MessageTs>,
        _paths: Vec<std::path::PathBuf>,
        _cx: &mut App,
    ) {
    }
    /// The session has its own file chooser and takes the files as bytes in
    /// memory (the browser app, which has no paths): the attach button opens
    /// [`Self::pick_files`] instead of the native file dialog. Off by default.
    fn picks_files(&self) -> bool {
        false
    }
    /// Opens the session's file chooser; what the user picks is staged on the
    /// draft of `c` (or its thread `thread`). Only called when
    /// [`Self::picks_files`].
    fn pick_files(&mut self, _c: ConversationId, _thread: Option<MessageTs>, _cx: &mut App) {}
    /// Detaches staged file `id` from the draft.
    fn unstage(&mut self, _c: ConversationId, _thread: Option<MessageTs>, _id: u64, _cx: &mut App) {
    }
    /// Cancels the upload `id` belongs to; its files stay staged as cancelled.
    fn cancel_staged(
        &mut self,
        _c: ConversationId,
        _thread: Option<MessageTs>,
        _id: u64,
        _cx: &mut App,
    ) {
    }
    /// Sends the upload `id` belonged to again (a failed or cancelled one).
    fn retry_staged(
        &mut self,
        _c: ConversationId,
        _thread: Option<MessageTs>,
        _id: u64,
        _cx: &mut App,
    ) {
    }
    /// Uploads the ready staged files in one message, `text` as its comment.
    fn send_staged(
        &mut self,
        _c: ConversationId,
        _thread: Option<MessageTs>,
        _text: Option<String>,
        _cx: &mut App,
    ) {
    }
    /// The composer of `c` (or its thread) sent or scheduled its own text:
    /// the stored draft that text came from is done with. A send that leaves
    /// the input alone (a GIF, a clip, a file) never says so.
    fn draft_sent(
        &mut self,
        _c: ConversationId,
        _thread: Option<MessageTs>,
        _sent: UnsavedDraft,
        _cx: &mut App,
    ) {
    }
    /// Uploads a recorded clip (a temp file the session owns from here on)
    /// as one message, `caption` as its text.
    fn send_clip(
        &mut self,
        _c: ConversationId,
        _thread: Option<MessageTs>,
        _clip: crate::clip_recorder::RecordedClip,
        _caption: Option<String>,
        _cx: &mut App,
    ) {
    }
    /// Uploads the file at `path` (a My GIFs file the user owns; it is never
    /// moved or deleted) at once as a message of its own. The draft's text and
    /// attachments stay.
    fn send_local_file(
        &mut self,
        _c: ConversationId,
        _thread: Option<MessageTs>,
        _path: std::path::PathBuf,
        _cx: &mut App,
    ) {
    }
    /// Sends the picked GIF as an uploaded file (`gifs.send_as = upload`);
    /// `send` is false when it goes into the draft instead. Returns whether the
    /// session took it: the default is false, and the composer sends the link.
    fn send_gif_upload(
        &mut self,
        _c: ConversationId,
        _thread: Option<MessageTs>,
        _item: &GifItem,
        _send: bool,
        _cx: &mut App,
    ) -> bool {
        false
    }
    /// Rows for the `@`, `#` and `:` pickers matching `query`, best first.
    fn completions(&self, _kind: CompletionKind, _query: &str) -> Vec<Completion> {
        Vec::new()
    }
    /// The member behind an `@` row: its picture and job title.
    fn completion_member(&self, _id: &UserId) -> Option<&Member> {
        None
    }
    /// Whether a person offered by the `@` picker is active, when known.
    fn completion_presence(&self, _id: &UserId) -> Option<bool> {
        None
    }
    /// Emoji used before in this workspace, newest first.
    fn recent_emoji(&self) -> Vec<EmojiRef> {
        Vec::new()
    }
    /// Records that `e` was picked, so it leads the Recent list.
    fn emoji_used(&mut self, _e: EmojiRef, _cx: &mut App) {}
    /// The user typed in the draft of `c` (its thread `thread` when set). A
    /// restored draft, an edit of a sent message or clearing it is not typing.
    fn typed(&mut self, _c: ConversationId, _thread: Option<MessageTs>, _cx: &mut App) {}
    /// Who is typing in `c` (its thread `thread` when set) now, oldest first,
    /// never self; `None` for a person not resolved yet.
    fn typing(&self, _c: &ConversationId, _thread: Option<&MessageTs>) -> Vec<Option<&Member>> {
        Vec::new()
    }
    /// Display name of the provider, for "Open in ...".
    fn provider_name(&self) -> &str {
        "provider"
    }
    /// How the conversation is named in copy ("#design-system"); `None` uses
    /// the generic wording.
    fn conversation_label(&self, _c: &ConversationId) -> Option<String> {
        None
    }
    /// Runs a built-in slash command; errors are shown under the composer.
    /// `here` is the conversation of the composer; `text` the encoded rest of
    /// a `/msg` line (mentions and links kept), `None` for other commands.
    fn run_slash(
        &mut self,
        _cmd: domain::SlashCommand,
        _here: &ConversationId,
        _text: Option<String>,
        _cx: &mut App,
    ) -> Result<(), domain::SlashError> {
        Ok(())
    }
    /// The slash commands apps of the workspace answer (none by default).
    fn app_commands(&self) -> &[domain::AppCommand] {
        &[]
    }
    /// Runs the app command `cmd` with `text` (the line after its name) in `c`
    /// or its thread `thread`. Never retried: it resolves once with the result.
    fn run_app_command(
        &mut self,
        _c: ConversationId,
        _thread: Option<MessageTs>,
        _cmd: domain::AppCommand,
        _text: String,
        _cx: &mut App,
    ) -> gpui::Task<Result<(), domain::AppCommandError>> {
        gpui::Task::ready(Err(domain::AppCommandError::Unknown))
    }
    /// Runs the plugin slash command of `run`: `None` when no plugin takes
    /// it (the composer then says it is unsupported); otherwise a task that
    /// ends with the draft to put back and an optional note, or why it
    /// failed.
    fn run_plugin_slash(
        &mut self,
        _run: crate::plugin_slash::PluginSlashRun,
        _cx: &mut App,
    ) -> Option<gpui::Task<Result<crate::plugin_slash::PluginSlashDone, String>>> {
        None
    }
    /// What the user did in a plugin's note above the composer; `Closed` when
    /// the note went away.
    fn plugin_note_event(
        &mut self,
        _view: &client_plugin_view::ViewId,
        _event: client_plugin_view::ViewEvent,
        _cx: &mut App,
    ) {
    }
    /// Opens `c` in the provider's own client.
    fn open_in_provider(&mut self, _c: &ConversationId, _cx: &mut App) {}
    /// The provider's wire markup for composed text (plain text by default).
    fn encode(&self, t: &ComposedText) -> String {
        t.text.to_string()
    }
    /// The inverse of [`Self::encode`]: a sent message's markup as composed text, its
    /// mentions and links as spans, so editing it keeps them (plain text by default).
    fn decode(&self, markup: &str) -> ComposedText {
        ComposedText::plain(markup)
    }
    /// Custom emoji of the workspace, for the composer's emoji picker.
    fn picker_custom_emoji(&self) -> Vec<domain::CustomEmoji> {
        Vec::new()
    }
    /// The workspace's image for custom emoji `shortcode`, so the input draws
    /// it in place of `:shortcode:`. `None` paints the token as text.
    fn custom_emoji_image(&self, _shortcode: &str) -> Option<domain::ImageRef> {
        None
    }
    /// The conversation's name for the draft placeholder ("Message
    /// #design-system"), when the host knows it.
    fn conversation_placeholder(&self, _c: &ConversationId) -> Option<SharedString> {
        None
    }
    /// Pre-send checks of `draft`, the text about to be sent: `None` when
    /// no plugin checks drafts, so Send goes out at once; otherwise a task
    /// with the findings of the checks that answered within their time
    /// budget (a slow or failing check is skipped, never waited on).
    fn presend_check(
        &mut self,
        _draft: &str,
        _cx: &mut App,
    ) -> Option<gpui::Task<Vec<crate::presend::PresendFinding>>> {
        None
    }
    /// Presets, zone and capability for the Send later menu.
    fn send_later(&self, _cx: &App) -> crate::send_later::SendLaterConfig {
        crate::send_later::SendLaterConfig {
            presets: Vec::new(),
            zone: jiff::tz::TimeZone::system(),
            clock: settings::Clock::H24,
            server: self.capabilities().scheduled_send,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum ComposerEvent {
    Submit {
        body: ComposedText,
    },
    SubmitEdit {
        id: MessageId,
        body: ComposedText,
    },
    /// A reply in reply mode; `broadcast` also sends it to the conversation.
    SubmitReply {
        root: MessageId,
        body: ComposedText,
        broadcast: bool,
    },
    /// Send at `post_at` (unix seconds) instead of now.
    Schedule {
        body: ComposedText,
        post_at: i64,
    },
    Cancel,
    /// The composer entered edit mode on a message (`Some`) or left it
    /// (`None`: saved, cancelled or the conversation changed). The host marks
    /// the message in its timeline.
    EditingChanged(Option<MessageId>),
}

/// The composer's pickers whose buttons toggle them.
#[derive(PartialEq)]
enum PickerKind {
    Emoji,
    Gif,
}

/// The height the "is typing" line grows to or fades from before it has
/// been painted once: one text line and its top padding. Once painted, the
/// line's own height is used (it wraps in a narrow pane).
fn typing_line_estimate() -> gpui::Pixels {
    metrics::SPACE_4 + metrics::SPACE_8
}

/// The "is typing" line as drawn.
struct TypingShown {
    text: SharedString,
    names: std::sync::Arc<[std::ops::Range<usize>]>,
    dots: Entity<crate::typing_dots::TypingDots>,
    /// The height of the line's content as last painted, which the grow-in
    /// and the fade-out are measured against.
    height: Rc<std::cell::Cell<Option<Pixels>>>,
    /// The fade-out timer; set while the line is leaving.
    leaving: Option<gpui::Task<()>>,
}

/// A draft the user changed in a composer since it was filled, for the host to
/// store (see [`Composer::unsaved_draft`]).
#[derive(Clone, Debug, PartialEq)]
pub struct UnsavedDraft {
    pub text: ComposedText,
    /// The stored draft the composer was filled with (blank: none). A blank
    /// `text` deletes this one only, not a newer one from another window.
    pub replaces: ComposedText,
}

/// The stored draft a composer was last filled with.
struct FilledDraft {
    stored: ComposedText,
    /// The composer's text right after: markup may not read back the same.
    shown: ComposedText,
}

impl FilledDraft {
    fn blank() -> Self {
        Self {
            stored: ComposedText::plain(""),
            shown: ComposedText::plain(""),
        }
    }
}

fn blank_draft(t: &ComposedText) -> bool {
    t.text.trim().is_empty()
}

/// The same draft: equal, or both blank (a blank draft is no draft).
fn same_draft(a: &ComposedText, b: &ComposedText) -> bool {
    a == b || (blank_draft(a) && blank_draft(b))
}

pub struct Composer<S: ComposerSource + 'static> {
    session: gpui::Entity<S>,
    conversation: ConversationId,
    /// Where the chevron's success mark shows after a schedule.
    scheduled_mark: SharedString,
    /// The "is typing" line as drawn: kept past the end of the typing while
    /// it fades out.
    typing: Option<TypingShown>,
    input: Entity<TextInput>,
    editing: Option<MessageId>,
    /// The draft that was in the input when the edit began; it comes back
    /// when the edit ends, and it is what a host stores meanwhile.
    stash: Option<ComposedText>,
    /// What the draft was filled with: a draft that still equals it was not
    /// touched, so there is nothing to store.
    filled: FilledDraft,
    /// What a pop-out of this draft stored as it closed, while the composer
    /// showed its own text: stored after that text ([`Self::keep_after`]).
    after: Option<ComposedText>,
    /// Set in reply mode: the thread root replies go to.
    reply_root: Option<MessageId>,
    /// The composer sits on `bg.app` (the main pane) rather than on the panel
    /// surface (a thread or pop-out panel).
    app_ground: bool,
    /// Replaces the placeholder (a thread's "Reply…"); `None` uses the
    /// conversation's own.
    placeholder: Option<SharedString>,
    /// The host's outer padding (top, right, bottom, left); `None` keeps the
    /// main window's 12 by 8.
    outer_pad: Option<(gpui::Pixels, gpui::Pixels, gpui::Pixels, gpui::Pixels)>,
    broadcast: bool,
    upload_dir: Option<std::path::PathBuf>,
    notice: Option<Notice>,
    /// The open `@`, `#` or `:` picker.
    popup: Option<Popup>,
    /// The next text change is a restore: do not open the slash menu for it.
    quiet_slash: bool,
    /// Start of a trigger word whose picker the user closed with Escape.
    dismissed: Option<usize>,
    /// The next input change is a program setting the text (a draft, an edit), not typing.
    quiet: bool,
    /// The open `/` command menu.
    slash: Option<SlashState>,
    /// The slash menu's list, scrolled to keep the selected row in view.
    slash_scroll: gpui::ScrollHandle,
    /// The user closed the menu with Escape; it stays closed until the text stops being a command name.
    slash_dismissed: bool,
    /// Why the last slash command did not run, with the text it was typed as.
    slash_notice: Option<(SlashNotice, String)>,
    /// The app command on its way; one at a time, dropped with the composer.
    app_command_task: Option<gpui::Task<()>>,
    /// A plugin's slash command that is running: the text as it was at Enter.
    plugin_slash: Option<PluginSlashRunning>,
    /// The note a plugin's command left above the composer.
    plugin_note: Option<PluginNoteState>,
    link: Option<LinkEditor>,
    /// The link under the caret (for the card and the toolbar's active state).
    link_card: Option<LinkCard>,
    /// The card is visible: the caret moved onto the link, and Escape or a text edit has not
    /// hidden it since.
    link_card_shown: bool,
    /// The input's text changed since the card last looked.
    text_edited: bool,
    /// The input's selection when the card last looked: a move of it shows the card again.
    link_card_sel: (std::ops::Range<usize>, u64),
    /// Keeps the card's keys and focus together while a button of it has the focus.
    link_card_focus: FocusHandle,
    /// The card's first button (Edit): where Tab from the message input lands.
    link_card_edit: FocusHandle,
    /// Where the editor and the card were last painted, so they stay put for the frame in
    /// which an edit makes the input's layout stale.
    link_anchor: std::cell::Cell<Option<gpui::Bounds<Pixels>>>,
    link_card_anchor: std::cell::Cell<Option<gpui::Bounds<Pixels>>>,
    /// A press outside closed the editor: its toolbar button must leave it closed.
    link_just_closed: crate::menu_toggle::JustClosed,
    /// The toolbar buttons' accessible names, built once and again when the language changes.
    toolbar_labels: ToolbarLabels,
    /// The long paste waiting for a choice: snippet or plain text.
    snippet_offer: Option<SnippetOffer>,
    /// A paste too large for a snippet, held until it is attached as a file or dropped.
    oversized: Option<String>,
    /// Font family of code (the snippet offer's preview).
    code_font: SharedString,
    send_key: settings::SendKey,
    /// The send-key hint, built when settings change, never per render.
    key_hint: crate::keycap::Glyphs,
    /// hint while editing a message ("esc to cancel · enter to save"), built with `key_hint`.
    edit_key_hint: crate::keycap::Glyphs,
    /// The key context, built when the send key changes, never per render.
    key_context: gpui::KeyContext,
    send_later: Option<SendLaterState>,
    /// The menu just closed, kept while it fades out.
    send_later_gone: Option<SendLaterState>,
    /// The emoji picker opened by the emoji button.
    emoji_picker: Option<Entity<crate::emoji_picker::EmojiPicker>>,
    /// The GIF picker opened by the GIF button or `/gif`.
    gif_picker: Option<Entity<GifPickerView>>,
    /// An outside press just closed this picker (so the press on its button
    /// does not reopen it).
    picker_just_closed: crate::menu_toggle::JustClosed<PickerKind>,
    /// The ground last given to Send, for [`Self::send_ground`].
    send_ground: gpui::Hsla,
    /// The text the edit started from, to leave the message alone when nothing changed.
    edit_original: Option<ComposedText>,
    _picker_subs: Vec<Subscription>,
    _gif_subs: Vec<Subscription>,
    /// Move focus back to the text field on the next frame.
    refocus: bool,
    /// The Join of a channel the user is not in; it takes the focus while
    /// the strip shows.
    join_focus: FocusHandle,
    /// The last frame showed the Join strip (a join that lands hands the
    /// focus to the input).
    join_shown: bool,
    /// The Join strip's words, built when the language changes.
    join_text: JoinText,
    /// The action row's keyboard-reachable buttons, kept across frames so one
    /// key handler on the row serves them all.
    tool_focus: ToolFocus,
    /// Repaints when a tool gains or loses the focus; set on the first render.
    tool_focus_subs: Vec<Subscription>,
    /// The clip recorder and its review, in place of the message box while open.
    recorder: recorder::RecorderUi,
    /// Pre-send checks running on the draft, or their findings on show.
    presend: Option<Presend>,
    /// A late editor result (baseline, text) waiting for another editor or
    /// the pre-send strip to end: one slot, taken only while the draft still
    /// holds the baseline.
    late: Option<(ComposedText, ComposedText)>,
    /// The draft is out in the user's editor: the composer is read-only.
    external: Option<ExternalEdit>,
    _input_changed: Subscription,
    /// Tells the session about the user's own typing (never a restored draft).
    _input_typed: Subscription,
    /// Forgets the plugin note's view when the composer goes away.
    _release: Subscription,
}

/// A plugin's slash command in flight: the composer text at Enter (the
/// answer applies only while it is still there) and the running task.
struct PluginSlashRunning {
    text: String,
    _task: gpui::Task<()>,
}

/// The note above the composer: the plugin's tree in host chrome.
struct PluginNoteState {
    plugin: SharedString,
    note: crate::plugin_slash::PluginNote,
    ui: crate::plugin_view::ViewUi,
    on_event: crate::plugin_view::OnViewEvent,
}

/// Pre-send checks of one draft: `text` is the draft as it was checked, so
/// an edit to it drops the checks or their findings.
enum Presend {
    Checking {
        text: String,
        _task: gpui::Task<()>,
    },
    Found {
        text: String,
        findings: Vec<crate::presend::PresendFinding>,
    },
}

impl Presend {
    fn text(&self) -> &str {
        match self {
            Presend::Checking { text, .. } | Presend::Found { text, .. } => text,
        }
    }
}

/// The optional buttons of the action row.
/// The focus handles of the action row's buttons that Enter and Space press.
#[derive(Clone)]
struct ToolFocus {
    emoji: FocusHandle,
    gif: FocusHandle,
    mention: FocusHandle,
    record: FocusHandle,
    commands: FocusHandle,
}

impl ToolFocus {
    fn new(cx: &mut App) -> Self {
        let h = || cx.focus_handle().tab_stop(true);
        Self {
            emoji: h(),
            gif: h(),
            mention: h(),
            record: h(),
            commands: h(),
        }
    }
}

struct ToolSet {
    attach: bool,
    gif: bool,
    record: bool,
}

/// Whether `ev` is a plain Enter or Space press that activates a focused
/// button, and keeps it from reaching a parent either way.
fn activation_key(ev: &gpui::KeyDownEvent, cx: &mut App) -> bool {
    let k = &ev.keystroke;
    if k.modifiers.platform || k.modifiers.control || k.modifiers.alt {
        return false;
    }
    if matches!(k.key.as_str(), "enter" | "space") {
        cx.stop_propagation();
        return !k.modifiers.shift && !ev.is_held;
    }
    false
}

/// The Join strip's words in the active language.
#[derive(Clone, PartialEq)]
struct JoinText {
    prompt: SharedString,
    join: SharedString,
    joining: SharedString,
    attach: SharedString,
    emoji: SharedString,
    gif: SharedString,
    mention: SharedString,
    commands: SharedString,
    record: SharedString,
}

impl JoinText {
    fn new(cx: &App) -> Self {
        Self {
            prompt: t!(cx, "composer-join-prompt").into_owned().into(),
            join: t!(cx, "composer-join").into_owned().into(),
            joining: t!(cx, "composer-joining").into_owned().into(),
            attach: t!(cx, "composer-attach").into_owned().into(),
            emoji: t!(cx, "composer-emoji").into_owned().into(),
            gif: t!(cx, "composer-gif").into_owned().into(),
            mention: t!(cx, "composer-mention").into_owned().into(),
            commands: t!(cx, "composer-commands").into_owned().into(),
            record: t!(cx, "composer-record").into_owned().into(),
        }
    }
}

struct Popup {
    kind: CompletionKind,
    /// Byte offset of the trigger character.
    start: usize,
    query: String,
    items: Vec<Completion>,
    selected: usize,
}

impl<S: ComposerSource + 'static> EventEmitter<ComposerEvent> for Composer<S> {}

impl<S: ComposerSource + 'static> Composer<S> {
    pub fn new(
        session: gpui::Entity<S>,
        conversation: ConversationId,
        cx: &mut Context<Self>,
    ) -> Self {
        let input = cx.new(TextInput::new);
        // Custom emoji show their image in the message box, as in a sent message.
        let images = session.clone();
        input.update(cx, |i, _| {
            // Shift-Tab from the next control comes back to the message box.
            i.set_tab_stop(true);
            // Bold, quotes and the rest show as styles; the markers appear on send.
            i.set_live_format(true);
            i.set_span_images(Rc::new(move |inline, cx| match inline {
                Inline::Emoji(e) if e.unicode.is_none() => {
                    images.read(cx).custom_emoji_image(&e.shortcode)
                }
                _ => None,
            }));
        });
        // Repaint with the input (placeholder, focus ring).
        let sub = cx.observe(&input, |this, input, cx| {
            if this
                .presend
                .as_ref()
                .is_some_and(|p| p.text() != input.read(cx).text())
            {
                this.presend = None;
                // Typed over the strip: a pending late result is older than
                // the typing, and the strip held the baseline, so it can only
                // be dropped. No draft write happens inside this observer.
                this.late = None;
            }
            this.refresh_popup(cx);
            let edited = std::mem::take(&mut this.text_edited);
            this.sync_link_card(edited, cx);
            cx.notify();
        });
        let typed = cx.subscribe(&input, |this, input, _: &TextInputEvent, cx| {
            this.text_edited = true;
            if this.convert_typed_emoji(cx) {
                return;
            }
            let i = input.read(cx);
            if !i.user_edit() || this.editing.is_some() || i.text().trim().is_empty() {
                return;
            }
            let (c, thread) = (this.conversation.clone(), this.thread_ts());
            this.session.update(cx, |s, cx| s.typed(c, thread, cx));
        });
        cx.observe_global::<settings::SettingsStore>(|this, cx| {
            let font = crate::live_settings::code_font(cx);
            if font != this.code_font {
                this.code_font = font;
                cx.notify();
            }
            let key = crate::live_settings::send_key(cx);
            let hint = Self::key_hint(key, false, cx);
            let edit_hint = Self::key_hint(key, true, cx);
            if key != this.send_key || hint != this.key_hint || edit_hint != this.edit_key_hint {
                this.send_key = key;
                this.key_hint = hint;
                this.edit_key_hint = edit_hint;
                this.key_context = Self::key_context(key, cx.entity_id());
                cx.notify();
            }
            let join_text = JoinText::new(cx);
            if join_text != this.join_text {
                this.join_text = join_text;
                cx.notify();
            }
        })
        .detach();
        cx.observe_global::<i18n::gpui::I18n>(|this, cx| {
            this.toolbar_labels = ToolbarLabels::new(cx);
            this.join_text = JoinText::new(cx);
            cx.notify();
        })
        .detach();
        let release = cx.on_release(|this, cx| {
            if let Some(n) = this.plugin_note.take() {
                crate::plugin_slash::PluginNotes::unregister(&n.note.view, cx);
                this.session.update(cx, |s, cx| {
                    s.plugin_note_event(&n.note.view, client_plugin_view::ViewEvent::Closed, cx)
                });
            }
        });
        let scheduled_mark = crate::copy_feedback::schedule_key(&conversation);
        Self {
            session,
            conversation,
            scheduled_mark,
            typing: None,
            input,
            editing: None,
            stash: None,
            filled: FilledDraft::blank(),
            after: None,
            reply_root: None,
            app_ground: true,
            placeholder: None,
            outer_pad: None,
            broadcast: false,
            upload_dir: crate::upload::uploads_dir(),
            notice: None,
            popup: None,
            dismissed: None,
            quiet: false,
            quiet_slash: false,
            slash: None,
            slash_scroll: gpui::ScrollHandle::new(),
            slash_dismissed: false,
            slash_notice: None,
            app_command_task: None,
            plugin_slash: None,
            plugin_note: None,
            link: None,
            link_card: None,
            link_card_shown: false,
            text_edited: false,
            link_card_sel: (0..0, 0),
            link_card_focus: cx.focus_handle(),
            link_card_edit: cx.focus_handle().tab_stop(true),
            link_anchor: Default::default(),
            link_card_anchor: Default::default(),
            link_just_closed: Default::default(),
            toolbar_labels: ToolbarLabels::new(cx),
            snippet_offer: None,
            oversized: None,
            code_font: crate::live_settings::code_font(cx),
            send_key: crate::live_settings::send_key(cx),
            key_hint: Self::key_hint(crate::live_settings::send_key(cx), false, cx),
            edit_key_hint: Self::key_hint(crate::live_settings::send_key(cx), true, cx),
            key_context: Self::key_context(crate::live_settings::send_key(cx), cx.entity_id()),
            send_later: None,
            send_later_gone: None,
            emoji_picker: None,
            gif_picker: None,
            picker_just_closed: Default::default(),
            send_ground: gpui::transparent_black(),
            edit_original: None,
            _picker_subs: Vec::new(),
            _gif_subs: Vec::new(),
            refocus: false,
            join_focus: cx.focus_handle(),
            join_shown: false,
            join_text: JoinText::new(cx),
            tool_focus: ToolFocus::new(cx),
            tool_focus_subs: Vec::new(),
            recorder: recorder::RecorderUi::default(),
            presend: None,
            late: None,
            external: None,
            _input_changed: sub,
            _input_typed: typed,
            _release: release,
        }
    }

    /// Where pasted images are written before they are uploaded.
    pub fn set_upload_dir(&mut self, dir: std::path::PathBuf) {
        self.upload_dir = Some(dir);
    }

    /// No uploads folder, as in the browser app (no filesystem): paste, attach
    /// and recording are unavailable. Tests pin that case.
    pub fn clear_upload_dir(&mut self, cx: &mut Context<Self>) {
        self.upload_dir = None;
        cx.notify();
    }

    /// Whether files can be attached here: the platform has a filesystem and a
    /// file picker. The attach button and the recorder are left out without.
    pub(crate) fn files_supported(&self) -> bool {
        self.upload_dir.is_some()
    }

    /// Which optional buttons the action row shows; `render` and
    /// [`Self::tool_buttons`] both read it, so they cannot drift.
    fn tool_set(&self, cx: &App) -> ToolSet {
        ToolSet {
            attach: self.can_attach(cx),
            gif: self.gif_button_shown(cx),
            record: self.record_button_shown(cx),
        }
    }

    /// The buttons of the action row in drawing order: their debug id and
    /// accessible name in the active language.
    pub fn tool_buttons(&self, cx: &App) -> Vec<(&'static str, SharedString)> {
        let set = self.tool_set(cx);
        let t = &self.join_text;
        let mut v = Vec::with_capacity(6);
        if set.attach {
            v.push(("composer-attach", t.attach.clone()));
        }
        v.push(("composer-emoji", t.emoji.clone()));
        if set.gif {
            v.push(("composer-gif", t.gif.clone()));
        }
        v.push(("composer-mention", t.mention.clone()));
        if set.record {
            v.push(("composer-record", t.record.clone()));
        }
        v.push(("composer-commands", t.commands.clone()));
        v
    }

    /// Whether the attach button shows: files can be staged from paths, or the
    /// session has its own chooser (the browser app).
    /// The tools of the action row in focus order, as `focused_tool` counts them.
    fn tool_handles(&self) -> [&FocusHandle; 5] {
        let f = &self.tool_focus;
        [&f.emoji, &f.gif, &f.mention, &f.record, &f.commands]
    }

    /// Which tool of the action row holds the focus, if one does.
    fn focused_tool(&self, window: &Window) -> Option<usize> {
        self.tool_handles()
            .iter()
            .position(|h| h.is_focused(window))
    }

    /// Repaint when a tool gains or loses the focus: only the focused tool
    /// draws its ring and takes Enter. Set once, on the first render.
    fn watch_tool_focus(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.tool_focus_subs.is_empty() {
            return;
        }
        let handles: Vec<FocusHandle> = self.tool_handles().into_iter().cloned().collect();
        for h in &handles {
            self.tool_focus_subs
                .push(cx.on_focus(h, window, |_, _, cx| cx.notify()));
            self.tool_focus_subs
                .push(cx.on_blur(h, window, |_, _, cx| cx.notify()));
        }
    }

    /// Enter or Space on a focused tool of the action row presses it.
    fn press_focused_tool(
        &mut self,
        ev: &gpui::KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let tool = self.focused_tool(window);
        let Some(tool) = tool else { return };
        if !activation_key(ev, cx) {
            return;
        }
        match tool {
            0 => self.toggle_emoji_picker(window, cx),
            1 => self.toggle_gif_picker(window, cx),
            2 => self.insert_trigger("@", cx),
            3 => self.open_recorder(cx),
            _ => self.insert_trigger("/", cx),
        }
    }

    fn can_attach(&self, cx: &App) -> bool {
        let s = self.session.read(cx);
        self.files_supported() || (s.picks_files() && !s.read_only())
    }

    /// Why the last attach was refused, if it was, in the active language.
    pub fn notice(&self, l: &Localizer) -> Option<String> {
        self.notice.as_ref().map(|n| n.text(l))
    }

    /// The thread the draft belongs to, in reply mode.
    fn thread_ts(&self) -> Option<MessageTs> {
        self.reply_root.as_ref().map(|r| r.ts.clone())
    }

    /// Files attached to this draft.
    pub fn staged_files(&self, cx: &App) -> Vec<StagedFile> {
        let thread = self.thread_ts();
        self.session
            .read(cx)
            .staged(&self.conversation, thread.as_ref())
    }

    /// Attaches `paths` to the draft (files over 1 GB are refused). They upload on Send.
    pub fn attach_paths(&mut self, paths: Vec<std::path::PathBuf>, cx: &mut Context<Self>) {
        if self.session.read(cx).read_only() {
            return;
        }
        let planned = crate::upload::plan(&paths);
        self.notice = (!planned.refused.is_empty()).then_some(Notice::Refused(planned.refused));
        if !planned.accepted.is_empty() {
            let c = self.conversation.clone();
            let thread = self.thread_ts();
            let n = planned.accepted.len();
            let ok: Vec<std::path::PathBuf> = planned
                .accepted
                .into_iter()
                .filter_map(|u| u.path().map(std::path::Path::to_path_buf))
                .collect();
            debug_assert_eq!(ok.len(), n, "a planned upload is always a path");
            self.session.update(cx, |s, cx| s.stage(c, thread, ok, cx));
        }
        cx.notify();
    }

    /// Detaches a staged file.
    pub fn remove_staged(&mut self, id: u64, cx: &mut Context<Self>) {
        let (c, thread) = (self.conversation.clone(), self.thread_ts());
        self.session
            .update(cx, |s, cx| s.unstage(c, thread, id, cx));
        self.keep_keyboard(cx);
    }

    /// Cancels the upload `id` is part of.
    pub fn cancel_staged(&mut self, id: u64, cx: &mut Context<Self>) {
        let (c, thread) = (self.conversation.clone(), self.thread_ts());
        self.session
            .update(cx, |s, cx| s.cancel_staged(c, thread, id, cx));
        self.keep_keyboard(cx);
    }

    /// Sends a failed or cancelled upload again.
    pub fn retry_staged(&mut self, id: u64, cx: &mut Context<Self>) {
        let (c, thread) = (self.conversation.clone(), self.thread_ts());
        self.session
            .update(cx, |s, cx| s.retry_staged(c, thread, id, cx));
        self.keep_keyboard(cx);
    }

    /// A chip's button acted (and may be gone): the keyboard goes back to the
    /// message box, as after the attach button.
    fn keep_keyboard(&mut self, cx: &mut Context<Self>) {
        self.refocus = true;
        cx.notify();
    }

    /// Writes a pasted image to a temp file and attaches it.
    pub fn paste_image(&mut self, img: &gpui::Image, cx: &mut Context<Self>) {
        if self.session.read(cx).read_only() {
            return;
        }
        let Some(dir) = self.upload_dir.as_deref() else {
            // No filesystem here (the browser app): pasted images wait for a
            // bytes source. Say so rather than drop the paste silently.
            self.notice = Some(Notice::PasteUnsupported);
            cx.notify();
            return;
        };
        match crate::upload::write_pasted_image(dir, img) {
            Ok(p) => self.attach_paths(vec![p], cx),
            Err(e) => {
                self.notice = Some(Notice::PasteFailed(e.to_string()));
                cx.notify();
            }
        }
    }

    /// Opens the file picker and attaches the chosen files.
    pub fn attach(&mut self, cx: &mut Context<Self>) {
        // The press focused the button; the keyboard goes back to the message box.
        self.refocus = true;
        cx.notify();
        if self.session.read(cx).picks_files() {
            let (c, thread) = (self.conversation.clone(), self.thread_ts());
            self.session.update(cx, |s, cx| s.pick_files(c, thread, cx));
            return;
        }
        let rx = cx.prompt_for_paths(gpui::PathPromptOptions {
            files: true,
            directories: false,
            multiple: true,
            prompt: None,
        });
        cx.spawn(async move |this, cx| {
            let picked = rx.await;
            this.update(cx, |c, cx| {
                if let Ok(Ok(Some(paths))) = picked {
                    c.attach_paths(paths, cx);
                }
                // The chooser took the window's focus; give it back.
                c.refocus = true;
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Inserts a picker's trigger (`@` or `/`) at the caret, after a space when
    /// the caret follows a word (a trigger only opens at a word start); the
    /// next input change opens the matching menu.
    fn insert_trigger(&mut self, trigger: &str, cx: &mut Context<Self>) {
        let insertion = {
            let i = self.input.read(cx);
            let selection = i.selection();
            let start = selection.anchor.min(selection.head);
            let needs_space = i
                .text()
                .get(..start)
                .and_then(|before| before.chars().next_back())
                .is_some_and(|c| !c.is_whitespace());
            if needs_space {
                format!(" {trigger}")
            } else {
                trigger.to_string()
            }
        };
        self.input
            .update(cx, |i, cx| i.replace_selection(&insertion, cx));
        self.refocus = true;
        cx.notify();
    }

    /// The link or Send-later field holding focus, if any. Composer key
    /// bindings also reach these fields (they sit inside the composer), so the
    /// message-input actions must not run while one has focus.
    fn focused_field(&self, window: &Window, cx: &App) -> Option<Entity<TextInput>> {
        let mut fields = self
            .link
            .iter()
            .flat_map(|l| [&l.text, &l.url])
            .chain(
                self.snippet_offer
                    .iter()
                    .flat_map(|o| [&o.title, &o.filter]),
            )
            .chain(
                self.send_later
                    .iter()
                    .filter_map(|s| s.custom.as_ref())
                    .flat_map(|c| [&c.date, &c.time]),
            );
        fields
            .find(|f| f.read(cx).focus_handle(cx).is_focused(window))
            .cloned()
    }

    fn paste(&mut self, _: &Paste, window: &mut Window, cx: &mut Context<Self>) {
        if !self.paste_clipboard(window, cx) {
            cx.propagate();
        }
    }

    /// Pastes the clipboard. False when there is nothing to read here (the
    /// browser app: its clipboard arrives with the page's own paste event),
    /// so the key is left to the browser instead of being swallowed.
    fn paste_clipboard(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        // A picker has the focus: the hidden input must not take its keys.
        if self.picker_open() {
            return true;
        }
        let Some(item) = cx.read_from_clipboard() else {
            return false;
        };
        let snippets = self.editing.is_none() && self.session.read(cx).supports_snippets();
        // A long paste while the offer's own fields have the focus is a second long paste.
        let second_paste = snippets
            && self.snippet_offer.is_some()
            && item
                .text()
                .is_some_and(|t| crate::snippet::offers_snippet(&t));
        if let Some(field) = self.focused_field(window, cx).filter(|_| !second_paste) {
            // A single-line field takes the text only.
            if let Some(t) = item.text() {
                let t = t.replace("\r\n", " ").replace(['\r', '\n'], " ");
                field.update(cx, |i, cx| i.replace_selection(&t, cx));
            }
            return true;
        }
        for e in item.into_entries() {
            match e {
                gpui::ClipboardEntry::Image(img) => self.paste_image(&img, cx),
                gpui::ClipboardEntry::ExternalPaths(p) => self.attach_paths(p.paths().to_vec(), cx),
                gpui::ClipboardEntry::String(s) => {
                    let t = s.text().replace("\r\n", "\n").replace('\r', "\n");
                    // A URL pasted over selected text links that text, as one undo step.
                    let link = {
                        let i = self.input.read(cx);
                        (!i.is_composing())
                            .then(|| paste_link(i.text(), i.spans(), i.selection().range(), &t))
                            .flatten()
                    };
                    if let Some(edit) = link {
                        self.input.update(cx, |i, cx| {
                            i.insert_span(edit.range, &edit.label, edit.inline, cx)
                        });
                    } else if snippets && crate::snippet::offers_snippet(&t) {
                        self.offer_snippet(t, window, cx);
                    } else {
                        self.input.update(cx, |i, cx| i.replace_selection(&t, cx));
                    }
                }
            }
        }
        true
    }

    /// Holds a long paste back and offers to share it as a snippet. A paste over
    /// [`crate::snippet::MAX_SNIPPET_BYTES`] is never a snippet: a notice offers to attach
    /// it as a file instead. An offer already open is not lost: its text goes into the
    /// draft before the new one opens.
    pub fn offer_snippet(&mut self, text: String, window: &mut Window, cx: &mut Context<Self>) {
        use crate::snippet::{Paste, classify_paste};
        let (lines, language) = match classify_paste(&text) {
            Paste::Short => {
                self.input
                    .update(cx, |i, cx| i.replace_selection(&text, cx));
                return;
            }
            Paste::TooLarge => {
                self.oversized = Some(text);
                self.notice = Some(Notice::PasteTooLarge);
                cx.notify();
                return;
            }
            Paste::Snippet { lines, language } => (lines, language),
        };
        self.paste_snippet_as_text(cx);
        let title = cx.new(TextInput::new);
        title.update(cx, |i, _| i.set_single_line(true));
        let filter = cx.new(TextInput::new);
        filter.update(cx, |i, _| {
            i.set_single_line(true);
            // Up and Down move through the list, not the caret.
            i.set_intercept_down(true);
        });
        // The language list follows what is typed in its filter: a new filter text
        // highlights its first match.
        let filter_sub = cx.observe(&filter, |this, filter, cx| {
            let text = filter.read(cx).text();
            if let Some(o) = &mut this.snippet_offer
                && o.filter_text != text
            {
                o.filter_text = text.to_string();
                o.selected = 0;
            }
            cx.notify();
        });
        // A paste that is plain prose is not "detected": the hint stays quiet for it.
        let auto = language.id != "text";
        window.focus(&title.read(cx).focus_handle(cx), cx);
        self.snippet_offer = Some(SnippetOffer {
            key: (self.conversation.clone(), self.thread_ts()),
            lines,
            text,
            title,
            filter,
            _filter_sub: filter_sub,
            focus: cx.focus_handle(),
            language,
            auto,
            menu_open: false,
            selected: 0,
            filter_text: String::new(),
            wrap: false,
            numbers: true,
            as_file: false,
        });
        cx.notify();
    }

    /// Flips one of the snippet dialog's options: wrap lines, line numbers or
    /// send as a file.
    pub fn toggle_snippet_option(&mut self, option: SnippetOption, cx: &mut Context<Self>) {
        if let Some(o) = &mut self.snippet_offer {
            match option {
                SnippetOption::Wrap => o.wrap = !o.wrap,
                SnippetOption::Numbers => o.numbers = !o.numbers,
                SnippetOption::AsFile => o.as_file = !o.as_file,
            }
            cx.notify();
        }
    }

    /// Lines of the long paste being offered as a snippet, if one is.
    pub fn snippet_offer_lines(&self) -> Option<usize> {
        self.snippet_offer.as_ref().map(|o| o.lines)
    }

    /// The language the offered snippet will have.
    pub fn snippet_offer_language(&self) -> Option<&'static crate::snippet::Language> {
        self.snippet_offer.as_ref().map(|o| o.language)
    }

    /// Sets the title of the offered snippet.
    pub fn set_snippet_title(&mut self, title: &str, cx: &mut Context<Self>) {
        if let Some(o) = &self.snippet_offer {
            o.title.update(cx, |i, cx| i.set_text(title, cx));
        }
    }

    /// Sets the language of the offered snippet (a [`crate::snippet::LANGUAGES`] id).
    pub fn set_snippet_language(&mut self, id: &str, cx: &mut Context<Self>) {
        if let (Some(o), Some(lang)) = (&mut self.snippet_offer, crate::snippet::language_by_id(id))
        {
            o.language = lang;
            o.auto = false;
            o.menu_open = false;
            cx.notify();
        }
    }

    /// The languages the open list shows: those matching its filter.
    fn offer_languages(o: &SnippetOffer, cx: &App) -> Vec<&'static crate::snippet::Language> {
        crate::snippet::filter_languages(o.filter.read(cx).text())
    }

    /// Opens the language list (focus in its filter) or closes it (focus back on the title).
    pub fn toggle_language_menu(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(o) = &mut self.snippet_offer else {
            return;
        };
        o.menu_open = !o.menu_open;
        if o.menu_open {
            o.filter.update(cx, |i, cx| i.set_text("", cx));
            o.filter_text.clear();
            let current = o.language.id;
            o.selected = crate::snippet::LANGUAGES
                .iter()
                .position(|l| l.id == current)
                .unwrap_or(0);
            window.focus(&o.filter.read(cx).focus_handle(cx), cx);
        } else {
            window.focus(&o.title.read(cx).focus_handle(cx), cx);
        }
        cx.notify();
    }

    /// Moves the highlight of the open language list by `delta` rows. False when it is closed.
    fn step_language(&mut self, delta: isize, cx: &mut Context<Self>) -> bool {
        let Some(o) = &self.snippet_offer else {
            return false;
        };
        if !o.menu_open {
            return false;
        }
        let n = Self::offer_languages(o, cx).len();
        if let Some(o) = &mut self.snippet_offer
            && n > 0
        {
            o.selected = (o.selected as isize + delta).rem_euclid(n as isize) as usize;
        }
        cx.notify();
        true
    }

    /// Picks the highlighted language of the open list. False when it is closed.
    fn pick_language(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(o) = &self.snippet_offer else {
            return false;
        };
        if !o.menu_open {
            return false;
        }
        let pick = Self::offer_languages(o, cx).get(o.selected).map(|l| l.id);
        let title = o.title.read(cx).focus_handle(cx);
        match pick {
            Some(id) => self.set_snippet_language(id, cx),
            None => {
                if let Some(o) = &mut self.snippet_offer {
                    o.menu_open = false;
                }
            }
        }
        window.focus(&title, cx);
        cx.notify();
        true
    }

    /// Stages the offered paste as a snippet of the draft it was pasted into.
    pub fn create_snippet(&mut self, cx: &mut Context<Self>) {
        let Some(o) = self.snippet_offer.take() else {
            return;
        };
        // Never stage into another draft than the paste's.
        if o.key != (self.conversation.clone(), self.thread_ts()) {
            cx.notify();
            return;
        }
        let title = o.title.read(cx).text().to_string();
        let snippet = NewSnippet {
            name: crate::snippet::file_name(&title, o.language),
            language: o.language.id.to_string(),
            text: o.text,
            as_file: o.as_file,
        };
        let (c, thread) = o.key;
        self.session
            .update(cx, |s, cx| s.stage_snippet(c, thread, snippet, cx));
        self.refocus = true;
        cx.notify();
    }

    /// Attaches the paste that was too large for a snippet as an ordinary text file.
    pub fn attach_oversized_paste(&mut self, cx: &mut Context<Self>) {
        let Some(text) = self.oversized.take() else {
            return;
        };
        self.notice = None;
        let file = NewSnippet {
            name: OVERSIZED_PASTE_NAME.to_string(),
            language: crate::snippet::plain().id.to_string(),
            text,
            as_file: true,
        };
        let (c, thread) = (self.conversation.clone(), self.thread_ts());
        self.session
            .update(cx, |s, cx| s.stage_snippet(c, thread, file, cx));
        self.refocus = true;
        cx.notify();
    }

    /// Puts the offered paste in the draft as ordinary text.
    pub fn paste_snippet_as_text(&mut self, cx: &mut Context<Self>) {
        let Some(o) = self.snippet_offer.take() else {
            return;
        };
        self.input
            .update(cx, |i, cx| i.replace_selection(&o.text, cx));
        self.refocus = true;
        cx.notify();
    }

    /// Puts the offered paste in the draft as a code block of the dialog's language.
    pub fn paste_snippet_as_code_block(&mut self, cx: &mut Context<Self>) {
        let Some(o) = self.snippet_offer.take() else {
            return;
        };
        let lang = domain::code_fence::language_id(o.language.id).filter(|id| *id != "text");
        self.input
            .update(cx, |i, cx| i.insert_code_block(&o.text, lang, cx));
        self.refocus = true;
        cx.notify();
    }

    /// Drops the offered paste.
    pub fn dismiss_snippet_offer(&mut self, cx: &mut Context<Self>) {
        if self.snippet_offer.take().is_some() {
            self.refocus = true;
            cx.notify();
        }
    }

    /// What the "is typing" line above the draft says, when anyone is typing.
    pub fn typing_text(&self, cx: &App) -> Option<String> {
        self.typing_line(cx).map(|(t, _)| t.to_string())
    }

    /// The "is typing" line and the byte ranges of the names in it (one or
    /// two people are named; three or more are "several people").
    fn typing_line(
        &self,
        cx: &App,
    ) -> Option<(SharedString, std::sync::Arc<[std::ops::Range<usize>]>)> {
        let thread = self.thread_ts();
        let l = cx.localizer();
        let names: Vec<String> = {
            let who = self
                .session
                .read(cx)
                .typing(&self.conversation, thread.as_ref());
            if who.is_empty() {
                return None;
            }
            who.into_iter()
                .take(3)
                .map(|m| crate::message_row::user_name(m, l))
                .collect()
        };
        let first = names.first().cloned().unwrap_or_default();
        let second = names.get(1).cloned().unwrap_or_default();
        let text = t!(
            l,
            "composer-typing",
            count = names.len(),
            first = first,
            second = second
        )
        .into_owned();
        let mut ranges = Vec::new();
        if names.len() <= 2 {
            let mut from = 0;
            for n in names.iter().filter(|n| !n.is_empty()) {
                if let Some(at) = text[from..].find(n.as_str()) {
                    let start = from + at;
                    ranges.push(start..start + n.len());
                    from = start + n.len();
                }
            }
        }
        Some((text.into(), ranges.into()))
    }

    /// The pre-send strip (board PluginPanel): a warning chip with the
    /// number of issues, the first issue and its plugin, then Fix (when the
    /// issue has one), Send anyway and Edit.
    fn render_presend(&self, cx: &mut Context<Self>) -> Option<gpui::AnyElement> {
        let Some(Presend::Found { findings, .. }) = &self.presend else {
            return None;
        };
        let has_fix = findings.first()?.fix.is_some();
        let count = findings.len();
        let line = self.presend_text(cx)?;
        let theme = cx.theme();
        let colors = *theme.colors();
        let tokens = themes::parla_tokens(theme);
        let warning = theme.status().warning;
        let chip_label = t!(cx, "composer-presend-chip", count = count).into_owned();
        let chip = div()
            .flex()
            .flex_none()
            .items_center()
            .gap(metrics::SPACE_2)
            .px(metrics::SPACE_4)
            .py(metrics::SPACE_1)
            .rounded(metrics::radius_full())
            .bg(tokens.warning_soft)
            .text_color(warning)
            .text_size(metrics::font_size_2xs())
            .font_weight(metrics::font_weight_semibold())
            .child(
                crate::icon::Icon::new(crate::icon::IconName::Alert)
                    .size(metrics::ICON_SIZE_SM)
                    .color(warning),
            )
            .child(chip_label);
        let button = |id: &'static str, label: String, kind| {
            crate::controls::button_small(id, label, kind, &colors)
                .debug_selector(move || id.into())
                .flex_none()
        };
        let fix = has_fix.then(|| {
            let b = button(
                "composer-presend-fix",
                t!(cx, "composer-presend-fix").into_owned(),
                crate::controls::ButtonKind::Primary,
            );
            crate::controls::on_activate(b, cx, |this, _, cx| this.presend_fix(cx))
        });
        let anyway = crate::controls::on_activate(
            button(
                "composer-presend-send-anyway",
                t!(cx, "composer-presend-send-anyway").into_owned(),
                crate::controls::ButtonKind::Secondary,
            ),
            cx,
            |this, _, cx| this.send_unchecked(cx),
        );
        let edit = crate::controls::on_activate(
            button(
                "composer-presend-edit",
                t!(cx, "composer-presend-edit").into_owned(),
                crate::controls::ButtonKind::Secondary,
            ),
            cx,
            |this, _, cx| this.presend_edit(cx),
        );
        Some(
            div()
                .id("composer-presend")
                .debug_selector(|| "composer-presend".into())
                .role(gpui::Role::Status)
                .aria_label(line.clone())
                .flex()
                .items_center()
                .gap(metrics::SPACE_4)
                .pb(metrics::SPACE_3)
                .child(chip)
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_size(metrics::font_size_xs())
                        .text_color(tokens.text_subtle)
                        .child(line),
                )
                .children(fix)
                .child(anyway)
                .child(edit)
                .into_any_element(),
        )
    }

    /// The strip above the input while a sent message is edited: "Editing
    /// message" and Cancel (the same as Escape).
    fn render_edit_strip(&self, cx: &mut Context<Self>) -> Option<gpui::AnyElement> {
        self.editing.as_ref()?;
        let theme = cx.theme();
        let colors = *theme.colors();
        let tokens = themes::parla_tokens(theme);
        let line = t!(cx, "composer-edit-banner").into_owned();
        let cancel = crate::controls::on_activate(
            crate::controls::button_small(
                "composer-edit-cancel",
                t!(cx, "composer-editing-cancel").into_owned(),
                crate::controls::ButtonKind::Secondary,
                &colors,
            )
            .debug_selector(|| "composer-edit-cancel".into())
            .flex_none(),
            cx,
            |this, _, cx| {
                this.cancel_edit(cx);
                this.refocus = true;
            },
        );
        Some(
            div()
                .id("composer-edit-strip")
                .debug_selector(|| "composer-edit-strip".into())
                .role(gpui::Role::Status)
                .aria_label(line.clone())
                .flex()
                .items_center()
                .gap(metrics::SPACE_4)
                .mx(metrics::SPACE_4)
                .mt(metrics::SPACE_2)
                .px(metrics::SPACE_4)
                .py(metrics::SPACE_2)
                .rounded(metrics::radius_md())
                .bg(colors.accent_soft)
                .child(
                    crate::icon::Icon::new(crate::icon::IconName::Pencil)
                        .size(metrics::ICON_SIZE_SM)
                        .color(tokens.accent_soft_text),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_size(metrics::font_size_xs())
                        .text_color(tokens.accent_soft_text)
                        .child(line),
                )
                .child(cancel)
                .into_any_element(),
        )
    }

    /// The banner while the draft is out in an external editor: "Editing in
    /// zed", Done and Cancel.
    fn render_external(&self, cx: &mut Context<Self>) -> Option<gpui::AnyElement> {
        let ext = self.external.as_ref()?;
        let theme = cx.theme();
        let colors = *theme.colors();
        let tokens = themes::parla_tokens(theme);
        let info = theme.status().info;
        let line = match &ext.name {
            Some(name) => t!(cx, "composer-editing-in", editor = name.to_string()).into_owned(),
            None => t!(cx, "composer-editing-in-default").into_owned(),
        };
        let button = |id: &'static str, label: String, kind| {
            crate::controls::button_small(id, label, kind, &colors)
                .debug_selector(move || id.into())
                .flex_none()
        };
        let done = crate::controls::on_activate(
            button(
                "composer-external-done",
                t!(cx, "composer-editing-done").into_owned(),
                crate::controls::ButtonKind::Primary,
            ),
            cx,
            |this, _, cx| this.finish_external(true, cx),
        );
        let cancel = crate::controls::on_activate(
            button(
                "composer-external-cancel",
                t!(cx, "composer-editing-cancel").into_owned(),
                crate::controls::ButtonKind::Secondary,
            ),
            cx,
            |this, _, cx| this.finish_external(false, cx),
        );
        Some(
            div()
                .id("composer-external-banner")
                .debug_selector(|| "composer-external-banner".into())
                .role(gpui::Role::Status)
                .aria_label(line.clone())
                .flex()
                .items_center()
                .gap(metrics::SPACE_4)
                .mx(metrics::SPACE_4)
                .mt(metrics::SPACE_2)
                .px(metrics::SPACE_4)
                .py(metrics::SPACE_2)
                .rounded(metrics::radius_md())
                .bg(tokens.info_soft)
                .child(
                    crate::icon::Icon::new(crate::icon::IconName::External)
                        .size(metrics::ICON_SIZE_SM)
                        .color(info),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_size(metrics::font_size_xs())
                        .text_color(colors.text)
                        .child(line),
                )
                .child(done)
                .child(cancel)
                .into_any_element(),
        )
    }

    /// Brings the drawn "is typing" line in step with who types now: it is
    /// updated or created at once, and kept for one fade-out when the typing
    /// ends (one timer per transition, none while idle).
    fn sync_typing(&mut self, cx: &mut Context<Self>) {
        let still = crate::motion::still(cx);
        match self.typing_line(cx) {
            Some((text, names)) => match &mut self.typing {
                Some(shown) => {
                    if shown.text != text {
                        shown.text = text;
                        shown.names = names;
                    }
                    shown.leaving = None;
                }
                None => {
                    self.typing = Some(TypingShown {
                        text,
                        names,
                        dots: cx.new(|_| crate::typing_dots::TypingDots::new()),
                        height: Rc::default(),
                        leaving: None,
                    });
                }
            },
            None => {
                let Some(shown) = &mut self.typing else {
                    return;
                };
                if still {
                    self.typing = None;
                } else if shown.leaving.is_none() {
                    shown.leaving = Some(cx.spawn(async move |this, cx| {
                        cx.background_executor()
                            .timer(metrics::duration_fast())
                            .await;
                        this.update(cx, |this, cx| {
                            this.typing = None;
                            cx.notify();
                        })
                        .ok();
                    }));
                }
            }
        }
    }

    fn render_typing(&self, cx: &App) -> Option<gpui::AnyElement> {
        let shown = self.typing.as_ref()?;
        let leaving = shown.leaving.is_some();
        let theme = cx.theme();
        let subtle = themes::parla_tokens(theme).text_subtle;
        let name_style = gpui::HighlightStyle {
            color: Some(theme.colors().text_muted),
            font_weight: Some(metrics::font_weight_semibold()),
            ..Default::default()
        };
        let id = if leaving {
            "composer-typing-leaving"
        } else {
            "composer-typing"
        };
        let measured = shown.height.clone();
        let content = div()
            .relative()
            .flex()
            .items_center()
            .gap(metrics::SPACE_4)
            // The dots line up with the message text column, as on the
            // board (68 px from the pane edge, past this frame's 20 px).
            .pl(crate::message_row::body_indent() - metrics::SPACE_7)
            .pr(metrics::SPACE_7)
            .pt(metrics::SPACE_4)
            .text_size(metrics::font_size_xs())
            .text_color(subtle)
            .child(shown.dots.clone())
            // `min_w_0`: a long line wraps in a narrow pane instead of
            // running past it.
            .child(
                div().min_w_0().child(
                    gpui::StyledText::new(shown.text.clone())
                        .with_highlights(shown.names.iter().cloned().map(|r| (r, name_style))),
                ),
            )
            // The content's own height, past the cap that clips it while it
            // animates.
            .child(
                gpui::canvas(
                    {
                        let measured = measured.clone();
                        move |b, _, _| measured.set(Some(b.size.height))
                    },
                    |_, _, _, _| {},
                )
                .absolute()
                .top_0()
                .left_0()
                .size_full(),
            );
        let line = div().id(id).debug_selector(|| id.into()).child(content);
        if crate::motion::still(cx) {
            return Some(Self::typing_live(line, shown).into_any_element());
        }
        // The painted height, or one line before the first paint.
        let full = move || measured.get().unwrap_or_else(typing_line_estimate);
        if leaving {
            // A fading line is not announced again: no role, label or live region.
            return Some(
                line.with_animation(
                    "composer-typing-out",
                    crate::motion::exit(),
                    move |el, t| {
                        let left = (1.0 - t).max(0.0);
                        el.overflow_hidden().opacity(left).max_h(full() * left)
                    },
                )
                .into_any_element(),
            );
        }
        Some(
            Self::typing_live(line, shown)
                .with_animation(
                    "composer-typing-in",
                    crate::motion::enter(),
                    move |el, t| {
                        // Once settled the line is left alone: it takes the
                        // height its text needs.
                        if t >= 1.0 {
                            return el;
                        }
                        el.overflow_hidden()
                            .opacity(t)
                            .max_h(full() * t)
                            .relative()
                            .top(metrics::SPACE_2 * (1.0 - t))
                    },
                )
                .into_any_element(),
        )
    }

    /// The line a screen reader hears: a polite live region with the text.
    fn typing_live(
        line: gpui::Stateful<gpui::Div>,
        shown: &TypingShown,
    ) -> gpui::Stateful<gpui::Div> {
        line
            // gpui has no `aria_live` and Role::Status alone leaves AccessKit's
            // `live` off: set it on the node.
            .role(gpui::Role::Status)
            .aria_label(shown.text.clone())
            .a11y_synthetic_children(crate::a11y::polite_live_region)
    }

    pub fn text<'a>(&self, cx: &'a App) -> &'a str {
        self.input.read(cx).text()
    }

    /// The text with the picked mentions and emoji, as typed (untrimmed).
    pub fn composed(&self, cx: &App) -> ComposedText {
        let (text, spans) = self.input.read(cx).composed_markup();
        ComposedText::new(&text, spans)
    }

    /// [`Self::composed`], trimmed; `None` when no visible text is left (an empty quote
    /// line has markup but nothing to send).
    fn body(&self, cx: &App) -> Option<ComposedText> {
        if self.input.read(cx).text().trim().is_empty() {
            return None;
        }
        trimmed_body(&self.composed(cx))
    }

    /// The rows of the open `@`, `#` or `:` picker, if one is open.
    pub fn completion_items(&self) -> Option<&[Completion]> {
        self.popup.as_ref().map(|p| p.items.as_slice())
    }

    /// Opens, updates or closes the picker for the word at the caret.
    fn refresh_popup(&mut self, cx: &mut Context<Self>) {
        self.refresh_slash(cx);
        let found = {
            let i = self.input.read(cx);
            match i.caret() {
                Some(caret) if !i.is_composing() => detect(i.text(), caret, i.spans()),
                _ => None,
            }
        };
        if std::mem::take(&mut self.quiet) {
            // Restored text keeps its triggers as text until the user types a new one.
            self.dismissed = found.map(|t| t.start);
            self.set_popup(None, cx);
            return;
        }
        let Some(t) = found else {
            self.dismissed = None;
            self.set_popup(None, cx);
            return;
        };
        if self.dismissed == Some(t.start) {
            self.set_popup(None, cx);
            return;
        }
        self.dismissed = None;
        if let Some(p) = &self.popup
            && p.kind == t.kind
            && p.start == t.start
            && p.query == t.query
        {
            return;
        }
        let s = self.session.read(cx);
        let mut items = s.completions(t.kind, &t.query);
        if t.kind == CompletionKind::Emoji {
            // Recently used first, in recency order; the rest keep their match order.
            let recent = s.recent_emoji();
            let rank = |c: &Completion| match &c.inline {
                domain::Inline::Emoji(e) => recent
                    .iter()
                    .position(|r| r.shortcode == e.shortcode)
                    .unwrap_or(usize::MAX),
                _ => usize::MAX,
            };
            items.sort_by_key(rank);
        }
        items.truncate(MAX_ITEMS);
        let l = cx.localizer();
        for it in &mut items {
            if let Some(n) = it.members {
                it.members_label = Some(
                    t!(&l, "composer-mention-group", count = n)
                        .into_owned()
                        .into(),
                );
            }
        }
        let popup = (!items.is_empty()).then_some(Popup {
            kind: t.kind,
            start: t.start,
            query: t.query,
            items,
            selected: 0,
        });
        self.set_popup(popup, cx);
    }

    fn set_popup(&mut self, p: Option<Popup>, cx: &mut Context<Self>) {
        self.popup = p;
        self.sync_intercept(cx);
    }

    /// The input leaves Down to the composer while any menu is open.
    fn sync_intercept(&mut self, cx: &mut Context<Self>) {
        let open = self.popup.is_some()
            || self.slash.is_some()
            || self.send_later.as_ref().is_some_and(|s| s.custom.is_none());
        self.input.update(cx, |i, _| i.set_intercept_down(open));
    }

    fn step_popup(&mut self, delta: isize, cx: &mut Context<Self>) {
        if let Some(st) = self.send_later.as_mut().filter(|s| s.custom.is_none()) {
            let n = st.choices.len() as isize + 1;
            st.selected = (st.selected as isize + delta).rem_euclid(n) as usize;
            cx.notify();
        } else if let Some(p) = &mut self.popup {
            let n = p.items.len() as isize;
            p.selected = (p.selected as isize + delta).rem_euclid(n) as usize;
            cx.notify();
        } else if let Some(m) = &mut self.slash {
            let n = m.items.len() as isize;
            m.selected = (m.selected as isize + delta).rem_euclid(n) as usize;
            self.slash_scroll.scroll_to_item(m.selected + 1);
            cx.notify();
        }
    }

    /// The rows of the open `/` command menu, if one is open.
    pub fn slash_items(&self) -> Option<&[SlashEntry]> {
        self.slash.as_ref().map(|m| m.items.as_slice())
    }

    /// Opens, updates or closes the slash menu for the text, and drops a stale notice.
    /// Marks a leading `/command` as a token: mono on the soft accent (board
    /// ComposerExtras). Not while editing a sent message.
    fn refresh_command_token(&mut self, cx: &mut Context<Self>) {
        let span = (self.editing.is_none() && sends_slash(self.input.read(cx)))
            .then(|| slash_menu::command_span(self.input.read(cx).text()))
            .flatten();
        let token = span.map(|range| {
            let theme = cx.theme();
            crate::text_input::InputToken {
                range,
                font_family: self.code_font.clone(),
                color: themes::parla_tokens(theme).accent_soft_text,
                background: theme.colors().accent_soft,
            }
        });
        self.input.update(cx, |i, _| i.set_token(token));
    }

    fn refresh_slash(&mut self, cx: &mut Context<Self>) {
        // Only the command query is copied: the field can hold a long draft.
        let (query, stale_notice) = {
            let i = self.input.read(cx);
            let text = i.text();
            // A styled first line (`*/x*`, a quote) sends text that does not start with
            // `/`: the serialized body decides, not the plain text.
            let query = (self.editing.is_none() && !i.is_composing() && sends_slash(i))
                .then(|| slash_menu::query(text))
                .flatten()
                .map(str::to_string);
            let stale = self
                .slash_notice
                .as_ref()
                .is_some_and(|(_, t)| t.as_str() != text);
            (query, stale)
        };
        self.refresh_command_token(cx);
        if stale_notice {
            self.slash_notice = None;
        }
        let restored = std::mem::take(&mut self.quiet_slash);
        let items = match &query {
            Some(q) => {
                let s = self.session.read(cx);
                slash_menu::entries_with(s.capabilities(), s.app_commands(), q, cx)
            }
            None => Vec::new(),
        };
        if query.is_none() || items.is_empty() {
            self.slash_dismissed = false;
            self.slash = None;
        } else if restored {
            // A restored draft keeps its `/` as text until the user types.
            self.slash_dismissed = true;
            self.slash = None;
        } else if self.slash_dismissed {
            self.slash = None;
        } else {
            let selected = self
                .slash
                .as_ref()
                .map_or(0, |m| m.selected)
                .min(items.len() - 1);
            self.slash_scroll.scroll_to_item(selected + 1);
            self.slash = Some(SlashState { items, selected });
        }
        self.sync_intercept(cx);
    }

    /// Writes the selected command name into the text. False when no menu is open.
    fn accept_slash(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(m) = self.slash.take() else {
            return false;
        };
        let Some(e) = m.items.get(m.selected) else {
            return false;
        };
        let line = format!("/{} ", e.name);
        let len = self.input.read(cx).text().len();
        self.slash_dismissed = false;
        self.input
            .update(cx, |i, cx| i.replace_range(0..len, &line, cx));
        self.sync_intercept(cx);
        cx.notify();
        true
    }

    /// Inserts the selected row in place of the trigger word. False when no picker is open.
    fn accept(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(p) = self.popup.take() else {
            return false;
        };
        let Some(item) = p.items.get(p.selected).cloned() else {
            return false;
        };
        let Some(caret) = self.input.read(cx).caret() else {
            return false;
        };
        let range = p.start..caret;
        let label = item.label.to_string();
        let emoji = match &item.inline {
            domain::Inline::Emoji(e) => Some(e.clone()),
            _ => None,
        };
        self.input.update(cx, |i, cx| match &emoji {
            // A standard emoji is its glyph, plain text; only custom ones are tokens.
            Some(e) if e.unicode.is_some() => i.replace_range(range, &format!("{label} "), cx),
            _ => {
                i.insert_span(range, &label, item.inline.clone(), cx);
                let end = i.caret().unwrap_or_default();
                i.replace_range(end..end, " ", cx);
            }
        });
        if let Some(e) = emoji {
            self.session.update(cx, |s, cx| s.emoji_used(e, cx));
        }
        self.set_popup(None, cx);
        cx.notify();
        true
    }

    fn dismiss_popup(&mut self, cx: &mut Context<Self>) -> bool {
        if self.close_send_later(cx) {
            return true;
        }
        if self.slash.take().is_some() {
            self.slash_dismissed = true;
            self.sync_intercept(cx);
            cx.notify();
            return true;
        }
        let Some(p) = self.popup.take() else {
            return false;
        };
        self.dismissed = Some(p.start);
        self.set_popup(None, cx);
        cx.notify();
        true
    }

    fn accept_completion(
        &mut self,
        _: &AcceptCompletion,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // A picker has the focus: the hidden input must not take its keys.
        if self.picker_open() {
            return;
        }
        // Tab moves between the custom date and time fields.
        if let Some(c) = self.send_later.as_ref().and_then(|s| s.custom.as_ref()) {
            let (d, t) = (
                c.date.read(cx).focus_handle(cx),
                c.time.read(cx).focus_handle(cx),
            );
            window.focus(if d.is_focused(window) { &t } else { &d }, cx);
            return;
        }
        // The link editor holds the focus: Tab cycles Text, URL, Cancel, Save and wraps.
        if let Some(l) = &self.link {
            let focus = l.focus.clone();
            self.move_focus_in(true, window, cx, |w, cx| focus.contains_focused(w, cx));
            return;
        }
        // A key that acts on a menu or a field does not also move the focus.
        let overlay = self.overlay_open();
        if self.accept(cx) || self.accept_slash(cx) {
            return;
        }
        // Consumed, not propagated: on the web a propagated Tab leaves the
        // browser's own focus navigation to move the page focus off the input.
        if overlay {
            return;
        }
        // The card on the link under the caret is next after the message input; Tab walks its
        // buttons and the last one returns to the input.
        if self.link_card_shown && self.link_card.is_some() {
            if self.link_card_focus.contains_focused(window, cx) {
                window.focus_next(cx);
                if !self.link_card_focus.contains_focused(window, cx) {
                    window.focus(&self.input.read(cx).focus_handle(cx), cx);
                }
                return;
            }
            if self.input.read(cx).focus_handle(cx).is_focused(window) {
                window.focus(&self.link_card_edit, cx);
                return;
            }
        }
        // Nothing open: Tab moves on to the next of the composer's own
        // controls (the buttons, the pickers), as GPUI has no Tab traversal
        // of its own.
        self.move_focus(true, window, cx);
    }

    /// A menu or a field is open: Tab and Shift-Tab belong to it.
    fn overlay_open(&self) -> bool {
        self.popup.is_some() || self.slash.is_some() || self.send_later.is_some()
    }

    /// Whether the focus is on one of this composer's own controls.
    fn has_focus_inside(&self, window: &Window, cx: &App) -> bool {
        let me = self.key_context.get(SCOPE_KEY);
        window
            .context_stack()
            .iter()
            .any(|c| me.is_some() && c.get(SCOPE_KEY) == me)
            && window.focused(cx).is_some()
    }

    /// Moves the focus to the next (or previous) tab stop, wrapping inside the
    /// composer: from its last stop to its first, never out to the page.
    fn move_focus(&self, forward: bool, window: &mut Window, cx: &mut App) {
        self.move_focus_in(forward, window, cx, |w, cx| self.has_focus_inside(w, cx));
    }

    /// [`Self::move_focus`] wrapping inside the region `inside` tells.
    fn move_focus_in(
        &self,
        forward: bool,
        window: &mut Window,
        cx: &mut App,
        inside: impl Fn(&Window, &App) -> bool,
    ) {
        let step = |window: &mut Window, cx: &mut App, forward: bool| {
            if forward {
                window.focus_next(cx)
            } else {
                window.focus_prev(cx)
            }
        };
        let Some(start) = window.focused(cx) else {
            return;
        };
        step(window, cx, forward);
        if inside(window, cx) {
            return;
        }
        // It left: walk back from where it was to the composer's other end.
        window.focus(&start, cx);
        let mut end = start;
        for _ in 0..MAX_TAB_STOPS {
            step(window, cx, !forward);
            match window.focused(cx) {
                Some(h) if inside(window, cx) && h != end => end = h,
                _ => break,
            }
        }
        window.focus(&end, cx);
    }

    /// Shift-Tab: back to the control before the focused one, wrapping.
    fn focus_previous(&mut self, _: &FocusPrevious, window: &mut Window, cx: &mut Context<Self>) {
        // A picker has the focus: the hidden input must not take its keys.
        if self.picker_open() {
            return;
        }
        if let Some(c) = self.send_later.as_ref().and_then(|s| s.custom.as_ref()) {
            let (d, t) = (
                c.date.read(cx).focus_handle(cx),
                c.time.read(cx).focus_handle(cx),
            );
            window.focus(if t.is_focused(window) { &d } else { &t }, cx);
            return;
        }
        // The link editor holds the focus: Shift-Tab walks it back and wraps.
        if let Some(l) = &self.link {
            let focus = l.focus.clone();
            self.move_focus_in(false, window, cx, |w, cx| focus.contains_focused(w, cx));
            return;
        }
        // Consumed, as in `accept_completion`: the page focus stays put.
        if self.overlay_open() {
            return;
        }
        // On the card: back along its buttons, and from the first to the message input.
        if self.link_card_focus.contains_focused(window, cx) {
            if self.link_card_edit.is_focused(window) {
                window.focus(&self.input.read(cx).focus_handle(cx), cx);
            } else {
                window.focus_prev(cx);
            }
            return;
        }
        self.move_focus(false, window, cx);
    }

    fn format_action(&mut self, f: Format, window: &mut Window, cx: &mut Context<Self>) {
        // A picker has the focus: the hidden input must not take its keys.
        if self.picker_open() {
            return;
        }
        if self.focused_field(window, cx).is_some() {
            return;
        }
        self.apply_format(f, cx);
        window.focus(&self.input.read(cx).focus_handle(cx), cx);
    }

    fn link_action(&mut self, _: &Link, window: &mut Window, cx: &mut Context<Self>) {
        // A picker has the focus: the hidden input must not take its keys.
        if self.picker_open() {
            return;
        }
        self.begin_link(window, cx);
    }

    fn picker_down(&mut self, _: &crate::text_input::Down, _: &mut Window, cx: &mut Context<Self>) {
        if self.step_language(1, cx) {
            return;
        }
        self.step_popup(1, cx);
    }

    /// Applies a formatting command to the selection (or the caret).
    pub fn apply_format(&mut self, f: Format, cx: &mut Context<Self>) {
        let kind = style_kind(f);
        if self.input.read(cx).is_composing() {
            return;
        }
        if let Some(kind) = kind {
            self.input.update(cx, |i, cx| i.toggle_style(kind, cx));
            cx.notify();
            return;
        }
        let edit = {
            let i = self.input.read(cx);
            format_edit(f, i.text(), i.selection().range())
        };
        self.input
            .update(cx, |i, cx| i.edit_ranges(&edit.edits, edit.select, cx));
        cx.notify();
    }

    /// Whether the link editor is open.
    pub fn link_prompt_open(&self) -> bool {
        self.link.is_some()
    }

    /// The link editor's Text field, while it is open.
    pub fn link_editor_text(&self) -> Option<Entity<TextInput>> {
        self.link.as_ref().map(|l| l.text.clone())
    }

    /// The link editor's URL field, while it is open.
    pub fn link_editor_url(&self) -> Option<Entity<TextInput>> {
        self.link.as_ref().map(|l| l.url.clone())
    }

    /// Whether the editor was opened on an existing link (its title says Edit, not Add).
    pub fn link_editor_editing_existing(&self) -> bool {
        self.link.as_ref().is_some_and(|l| l.editing_existing)
    }

    /// The message shown under the URL field.
    pub fn link_editor_error(&self) -> Option<LinkError> {
        self.link.as_ref().and_then(|l| l.error)
    }

    /// The URL of the link the card shows, while it is visible.
    pub fn link_card_url(&self) -> Option<std::sync::Arc<str>> {
        self.link_card
            .as_ref()
            .filter(|_| self.link_card_shown)
            .map(|c| c.at.url.clone())
    }

    /// Whether the caret is in a link (the toolbar's Link button is then active).
    pub fn link_active(&self) -> bool {
        self.link_card.is_some()
    }

    /// Opens the link editor for the current selection (or the caret, or the link it is in).
    pub fn begin_link(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.link.is_some() {
            return;
        }
        // A mention or slash list (or the Send-later field) would take Enter and Tab from
        // the editor: it closes first.
        while self.dismiss_popup(cx) {}
        let (text, spans, sel) = {
            let i = self.input.read(cx);
            (
                i.text().to_string(),
                i.spans().to_vec(),
                i.selection().range(),
            )
        };
        let (mut form, target) = form_for(&text, &spans, sel.clone());
        let editing_existing = !form.url.is_empty();
        let prior = editing_existing.then(|| link_at(&spans, sel)).flatten();
        if !editing_existing
            && let Some(u) = cx
                .read_from_clipboard()
                .and_then(|c| c.text())
                .and_then(|t| clipboard_url(&t))
        {
            form.url = u;
        }
        let strings = LinkStrings {
            title: if editing_existing {
                t!(cx, "composer-link-title-edit")
            } else {
                t!(cx, "composer-link-title-add")
            }
            .into_owned()
            .into(),
            text: t!(cx, "composer-link-text-label").into_owned().into(),
            url: t!(cx, "composer-link-url-label").into_owned().into(),
            save: t!(cx, "composer-link-save").into_owned().into(),
            cancel: t!(cx, "composer-link-cancel").into_owned().into(),
            empty: t!(cx, "composer-link-empty").into_owned().into(),
            invalid: t!(cx, "composer-link-invalid").into_owned().into(),
        };
        let field =
            |value: &str, placeholder: String, name: SharedString, cx: &mut Context<Self>| {
                let f = cx.new(TextInput::new);
                f.update(cx, |i, cx| {
                    i.set_single_line(true);
                    i.set_tab_stop(true);
                    i.set_aria_label(name);
                    i.set_placeholder_str(&placeholder);
                    i.set_text(value, cx);
                });
                f
            };
        let text_field = field(
            &form.text,
            t!(cx, "composer-link-text-placeholder").into_owned(),
            strings.text.clone(),
            cx,
        );
        let url_field = field(
            &form.url,
            t!(cx, "composer-link-placeholder").into_owned(),
            strings.url.clone(),
            cx,
        );
        let valid = validate(&form.url).is_ok();
        let input_focus = self.input.read(cx).focus_handle(cx);
        let subs = vec![
            cx.observe(&url_field, |this, url, cx| {
                let value = url.read(cx).text().to_string();
                if let Some(l) = &mut this.link {
                    let checked = validate(&value);
                    l.valid = checked.is_ok();
                    l.error = match checked {
                        Ok(_) => None,
                        Err(LinkError::Empty) => l.attempted.then_some(LinkError::Empty),
                        Err(e) => Some(e),
                    };
                }
                cx.notify();
            }),
            cx.observe(&text_field, |_, _, cx| cx.notify()),
            // The focus went to the message input (a click in it): the editor closes, so its
            // fixed target can never go stale and Enter there behaves normally.
            cx.on_focus_in(&input_focus, window, |this, _, cx| {
                this.close_link(cx);
            }),
        ];
        let first = if form.text.is_empty() {
            &text_field
        } else {
            &url_field
        };
        window.focus(&first.read(cx).focus_handle(cx), cx);
        self.link_card_shown = false;
        self.link_anchor.set(None);
        self.link = Some(LinkEditor {
            text: text_field,
            url: url_field,
            target,
            editing_existing,
            prior,
            focus: cx.focus_handle(),
            valid,
            error: None,
            attempted: false,
            strings,
            _subs: subs,
        });
        cx.notify();
    }

    /// Saves the editor's form as one link span over its target. False, with the editor kept
    /// open and the message shown, when the URL is not a web or mail address.
    fn save_link(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(l) = &mut self.link else {
            return false;
        };
        let form = LinkForm {
            text: l.text.read(cx).text().to_string(),
            url: l.url.read(cx).text().to_string(),
        };
        let edit = match save(&form, l.target.clone(), l.prior.as_ref()) {
            Ok(edit) => edit,
            Err(e) => {
                l.attempted = true;
                l.error = Some(e);
                cx.notify();
                return false;
            }
        };
        let target = l.target.clone();
        self.link = None;
        self.refocus = true;
        // A target the text no longer has, or one that cuts a mention, emoji or link in two,
        // is refused: inserting there would widen the edit and drop text.
        let fits = {
            let i = self.input.read(cx);
            target_ok(i.text(), i.spans(), target)
        };
        if fits {
            self.input.update(cx, |i, cx| {
                i.insert_span(edit.range, &edit.label, edit.inline, cx)
            });
        }
        cx.notify();
        fits
    }

    /// Links the selection (or, with none, the URL itself) to `url`, through the editor when
    /// it is open. False, with the editor kept open, when `url` is not a web or mail address.
    pub fn apply_link(&mut self, url: &str, cx: &mut Context<Self>) -> bool {
        if let Some(l) = &self.link {
            l.url.update(cx, |i, cx| i.set_text(url, cx));
            return self.save_link(cx);
        }
        let (text, spans, sel) = {
            let i = self.input.read(cx);
            (
                i.text().to_string(),
                i.spans().to_vec(),
                i.selection().range(),
            )
        };
        let (mut form, target) = form_for(&text, &spans, sel.clone());
        form.url = url.to_string();
        let prior = link_at(&spans, sel);
        let Ok(edit) = save(&form, target.clone(), prior.as_ref()) else {
            return false;
        };
        if !target_ok(&text, &spans, target) {
            return false;
        }
        self.input.update(cx, |i, cx| {
            i.insert_span(edit.range, &edit.label, edit.inline, cx)
        });
        self.refocus = true;
        cx.notify();
        true
    }

    fn close_link(&mut self, cx: &mut Context<Self>) -> bool {
        if self.link.take().is_none() {
            return false;
        }
        self.refocus = true;
        cx.notify();
        true
    }

    /// The card on the link under the caret follows the message input: it shows when the
    /// caret moves onto a link (or is put on it again by a click) and hides on a text edit.
    /// Notifies only on a change.
    fn sync_link_card(&mut self, edited: bool, cx: &mut Context<Self>) {
        let (at, sel) = {
            let i = self.input.read(cx);
            (
                link_at(i.spans(), i.selection().range()),
                // A click inside a link snaps the caret to the edge it may already be on:
                // the generation still tells that the caret was put down again.
                (i.selection().range(), i.selection_generation()),
            )
        };
        let moved = sel != self.link_card_sel;
        self.link_card_sel = sel;
        let same = self.link_card.as_ref().map(|c| &c.at) == at.as_ref();
        let shown = at.is_some()
            && self.link.is_none()
            && !edited
            && (moved || !same || self.link_card_shown);
        if same && shown == self.link_card_shown {
            return;
        }
        self.link_card_shown = shown;
        if !same {
            self.link_card = at.map(|at| LinkCard {
                url: at.url.to_string().into(),
                label: t!(cx, "composer-link-card-label", url = at.url.to_string())
                    .into_owned()
                    .into(),
                edit: t!(cx, "composer-link-card-edit").into_owned().into(),
                copy: t!(cx, "composer-link-card-copy").into_owned().into(),
                remove: t!(cx, "composer-link-card-remove").into_owned().into(),
                open: t!(cx, "composer-link-card-open").into_owned().into(),
                at,
            });
        }
        cx.notify();
    }

    /// Escape on the card: hide it until the caret moves.
    fn hide_link_card(&mut self, cx: &mut Context<Self>) -> bool {
        if !self.link_card_shown {
            return false;
        }
        self.link_card_shown = false;
        self.refocus = true;
        cx.notify();
        true
    }

    /// Edit on the card: open the editor on that link.
    fn edit_link_card(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(c) = &self.link_card else {
            return;
        };
        let range = c.at.range.clone();
        self.input.update(cx, |i, cx| i.select(range, cx));
        self.begin_link(window, cx);
    }

    /// Copy link on the card: the URL goes to the clipboard.
    fn copy_link_card(&mut self, cx: &mut Context<Self>) {
        if let Some(c) = &self.link_card {
            crate::copy_feedback::copy(
                "composer-link-card-copy",
                gpui::ClipboardItem::new_string(c.at.url.to_string()),
                cx,
            );
        }
        self.refocus = true;
        cx.notify();
    }

    /// Remove link on the card: the text stays, the link goes.
    fn remove_link_card(&mut self, cx: &mut Context<Self>) {
        if let Some(c) = &self.link_card {
            let range = c.at.range.clone();
            self.input.update(cx, |i, cx| i.remove_span(range, cx));
        }
        self.refocus = true;
        cx.notify();
    }

    /// Open link on the card.
    fn open_link_card(&mut self, cx: &mut Context<Self>) {
        // Only web and mail addresses leave the app, as for a link in a message.
        if let Some(c) = &self.link_card
            && let crate::links::LinkAction::OpenExternal(u) = crate::links::open_link(&c.at.url)
        {
            cx.open_url(&u);
        }
    }

    /// Why the last slash command did not run, in the active language.
    pub fn slash_notice(&self, l: &Localizer) -> Option<String> {
        self.slash_notice.as_ref().map(|(n, _)| match n {
            SlashNotice::Unsupported(name) => t!(l, "slash-unsupported", name = name).into_owned(),
            SlashNotice::Usage(name) => slash_menu::usage(l, name),
            SlashNotice::UnknownName(name) => t!(l, "slash-unknown-name", name = name).into_owned(),
            SlashNotice::NotHere(name) => t!(l, "slash-not-here", name = name).into_owned(),
            SlashNotice::NotInThread(name) => {
                t!(l, "slash-not-in-thread", name = name).into_owned()
            }
            SlashNotice::RemindRepeat => t!(l, "slash-remind-repeat-unsupported").into_owned(),
            SlashNotice::RemindOthers => t!(l, "slash-remind-others-unsupported").into_owned(),
            SlashNotice::AppNoAnswer(name) => {
                t!(l, "slash-app-no-answer", name = name).into_owned()
            }
            SlashNotice::AppFailed(name, error) => {
                t!(l, "slash-app-failed", name = name, error = error).into_owned()
            }
            SlashNotice::PluginFailed {
                plugin,
                name,
                error,
            } => t!(
                l,
                "slash-plugin-failed",
                plugin = plugin,
                name = name,
                error = error
            )
            .into_owned(),
            SlashNotice::PluginArgsTooLong(name) => t!(
                l,
                "slash-plugin-args-too-long",
                name = name,
                max = crate::plugin_slash::MAX_ARGS_BYTES
            )
            .into_owned(),
        })
    }

    /// "Open in {provider}", offered when the command is not supported here.
    pub fn slash_open_label(&self, cx: &App) -> Option<String> {
        match self.slash_notice {
            Some((SlashNotice::Unsupported(_), _)) => Some(
                t!(
                    cx,
                    "rich-open-in",
                    provider = self.session.read(cx).provider_name()
                )
                .into_owned(),
            ),
            _ => None,
        }
    }

    /// Opens the conversation in the provider's own client.
    pub fn open_in_provider(&mut self, cx: &mut Context<Self>) {
        let c = self.conversation.clone();
        self.session.update(cx, |s, cx| s.open_in_provider(&c, cx));
    }

    /// Runs the slash command `text`. True when it ran (the composer then empties).
    fn run_slash(&mut self, body: &ComposedText, cx: &mut Context<Self>) -> bool {
        let text = body.text.as_ref();
        let name = text
            .trim_start()
            .trim_start_matches('/')
            .split_whitespace()
            .next()
            .unwrap_or("")
            .to_ascii_lowercase();
        let notice = |n: SlashNotice| Some((n, text.to_string()));
        // An app command of the workspace runs through the provider.
        let app = (!slash_menu::is_builtin(&name))
            .then(|| {
                self.session
                    .read(cx)
                    .app_commands()
                    .iter()
                    .find(|c| c.name.eq_ignore_ascii_case(&name))
                    .cloned()
            })
            .flatten();
        if let Some(cmd) = app {
            self.run_app_command(cmd, body, cx);
            return false;
        }
        // Built-ins win, then the workspace's app commands, then plugins'.
        if let Some(cmd) = slash_menu::plugin_command(&name, cx) {
            self.run_plugin_slash(cmd, cx);
            return false;
        }
        let supported = slash_menu::available(self.session.read(cx).capabilities(), &name);
        self.slash_notice = match parse_slash(text) {
            None => return false,
            Some(_) if !supported => notice(SlashNotice::Unsupported(name)),
            Some(Err(SlashError::Unknown(n))) => notice(SlashNotice::Unsupported(n)),
            Some(Err(SlashError::Usage(_))) => notice(SlashNotice::Usage(name)),
            Some(Err(SlashError::UnknownName(n))) => notice(SlashNotice::UnknownName(n)),
            Some(Err(SlashError::NotHere(n))) => notice(SlashNotice::NotHere(n)),
            // A me-message goes to the conversation, never to a thread.
            Some(Ok(domain::SlashCommand::Me(_))) if self.thread_ts().is_some() => {
                notice(SlashNotice::NotInThread(name))
            }
            Some(Err(SlashError::RemindRepeatUnsupported)) => notice(SlashNotice::RemindRepeat),
            Some(Err(SlashError::RemindOthersUnsupported)) => notice(SlashNotice::RemindOthers),
            Some(Ok(cmd)) => {
                let here = self.conversation.clone();
                // `/msg`'s text goes out as the composer would send it, mentions and links kept.
                // `/me` takes the words after its name, the same way.
                let words = match cmd {
                    domain::SlashCommand::Msg { .. } => Some(2),
                    domain::SlashCommand::Me(_) => Some(1),
                    _ => None,
                };
                let msg = words
                    .and_then(|n| slash_menu::words_after(body, n))
                    .filter(|t| !t.text.is_empty())
                    .map(|t| ComposerSource::encode(self.session.read(cx), &t));
                let ran = self
                    .session
                    .update(cx, |s, cx| s.run_slash(cmd, &here, msg, cx));
                match ran {
                    Ok(()) => None,
                    Err(SlashError::Unknown(n)) => notice(SlashNotice::Unsupported(n)),
                    Err(SlashError::Usage(_)) => notice(SlashNotice::Usage(name)),
                    Err(SlashError::UnknownName(n)) => notice(SlashNotice::UnknownName(n)),
                    Err(SlashError::NotHere(n)) => notice(SlashNotice::NotHere(n)),
                    Err(SlashError::RemindRepeatUnsupported) => notice(SlashNotice::RemindRepeat),
                    Err(SlashError::RemindOthersUnsupported) => notice(SlashNotice::RemindOthers),
                }
            }
        };
        let ran = self.slash_notice.is_none();
        if ran {
            self.reset(cx);
        }
        cx.notify();
        ran
    }

    /// Runs the app command `cmd` for the line `body`. The input stays until
    /// the app has taken it; a failure keeps it and says why.
    fn run_app_command(
        &mut self,
        cmd: domain::AppCommand,
        body: &ComposedText,
        cx: &mut Context<Self>,
    ) {
        // One run at a time: a second Enter must not repeat what the app did.
        if self.app_command_task.is_some() {
            return;
        }
        let rest = slash_menu::words_after(body, 1).unwrap_or_else(|| ComposedText::plain(""));
        let text = ComposerSource::encode(self.session.read(cx), &rest);
        let (c, thread) = (self.conversation.clone(), self.thread_ts());
        let name = cmd.name.clone();
        let line = body.text.to_string();
        let run = self
            .session
            .update(cx, |s, cx| s.run_app_command(c, thread, cmd, text, cx));
        self.slash_notice = None;
        self.app_command_task = Some(cx.spawn(async move |this, cx| {
            let result = run.await;
            this.update(cx, |this, cx| {
                if let Some(t) = this.app_command_task.take() {
                    t.detach();
                }
                use domain::AppCommandError as E;
                let notice = match result {
                    Ok(()) => {
                        // Left alone meanwhile: it goes like a sent message.
                        if this.composed(cx).text.trim() == line.trim() {
                            this.reset(cx);
                        }
                        None
                    }
                    Err(E::NoAnswer) => Some(SlashNotice::AppNoAnswer(name)),
                    Err(E::NotInThreads) => Some(SlashNotice::NotInThread(name)),
                    Err(E::Unknown) => Some(SlashNotice::Unsupported(name)),
                    Err(E::Provider(e)) => Some(SlashNotice::AppFailed(name, e.to_string())),
                };
                if let Some(n) = notice {
                    this.slash_notice = Some((n, line));
                }
                cx.notify();
            })
            .ok();
        }));
        cx.notify();
    }

    /// Runs the plugin command `cmd` typed on the composer's first line,
    /// over the text below it. One run at a time; the composer keeps its
    /// text until the plugin answers.
    fn run_plugin_slash(&mut self, cmd: slash_menu::PluginSlash, cx: &mut Context<Self>) {
        if self.plugin_slash.is_some() {
            return;
        }
        let (text, head) = {
            let i = self.input.read(cx);
            (i.text().to_owned(), i.selection().head)
        };
        let Some((_, args, draft, cursor)) = crate::plugin_slash::split_line(&text, head) else {
            return;
        };
        let name = cmd.name.to_string();
        if args.len() > crate::plugin_slash::MAX_ARGS_BYTES {
            self.slash_notice = Some((SlashNotice::PluginArgsTooLong(name), text));
            cx.notify();
            return;
        }
        let run = crate::plugin_slash::PluginSlashRun {
            command: name.clone(),
            args,
            draft,
            cursor,
            conversation: self.conversation.clone(),
            thread: self.thread_ts(),
        };
        let Some(task) = self.session.update(cx, |s, cx| s.run_plugin_slash(run, cx)) else {
            self.slash_notice = Some((SlashNotice::Unsupported(name), text));
            cx.notify();
            return;
        };
        self.slash_notice = None;
        let plugin = cmd.plugin.to_string();
        let running = cx.spawn(async move |this, cx| {
            let result = task.await;
            this.update(cx, |this, cx| {
                this.plugin_slash_done(result, plugin, name, cx)
            })
            .ok();
        });
        self.plugin_slash = Some(PluginSlashRunning {
            text,
            _task: running,
        });
        cx.notify();
    }

    /// The plugin answered: its draft replaces the composer text when that
    /// is still what it was at Enter; a failure keeps the text and says why.
    fn plugin_slash_done(
        &mut self,
        result: Result<crate::plugin_slash::PluginSlashDone, String>,
        plugin: String,
        name: String,
        cx: &mut Context<Self>,
    ) {
        let Some(running) = self.plugin_slash.take() else {
            return;
        };
        let now = self.input.read(cx).text().to_owned();
        match result {
            Err(error) => {
                self.slash_notice = Some((
                    SlashNotice::PluginFailed {
                        plugin,
                        name,
                        error,
                    },
                    now,
                ));
            }
            Ok(done) => {
                if let Some(note) = done.note {
                    self.set_plugin_note(SharedString::from(plugin), note, cx);
                }
                if now == running.text {
                    if done.draft.is_empty() {
                        self.reset(cx);
                    } else {
                        self.set_text(done.draft, cx);
                    }
                }
            }
        }
        cx.notify();
    }

    /// Shows `note` above the composer, in place of the one before.
    fn set_plugin_note(
        &mut self,
        plugin: SharedString,
        note: crate::plugin_slash::PluginNote,
        cx: &mut Context<Self>,
    ) {
        self.forget_plugin_note(cx);
        let weak = cx.entity().downgrade();
        let ui = crate::plugin_view::ViewUi::new();
        let again = weak.clone();
        ui.set_on_change(move |_, cx| {
            again.update(cx, |_, cx| cx.notify()).ok();
        });
        ui.set_link_gate(note.links.clone());
        let view = note.view.clone();
        let on_event: crate::plugin_view::OnViewEvent = Rc::new(move |event, _, cx| {
            weak.update(cx, |this, cx| {
                this.session
                    .update(cx, |s, cx| s.plugin_note_event(&view, event, cx));
            })
            .ok();
        });
        let handler_view = note.view.clone();
        let target = cx.entity().downgrade();
        crate::plugin_slash::PluginNotes::register(
            handler_view,
            Rc::new(move |op, cx| {
                target
                    .update(cx, |this, cx| this.apply_plugin_note_op(op, cx))
                    .ok();
            }),
            cx,
        );
        self.plugin_note = Some(PluginNoteState {
            plugin,
            note,
            ui,
            on_event,
        });
    }

    /// The plugin's `ui.update`, `ui.patch` or `ui.close` on the note's view.
    fn apply_plugin_note_op(&mut self, op: crate::plugin_slash::NoteOp, cx: &mut Context<Self>) {
        use crate::plugin_slash::NoteOp;
        match op {
            NoteOp::Close => {
                if let Some(n) = self.plugin_note.take() {
                    crate::plugin_slash::PluginNotes::unregister(&n.note.view, cx);
                }
            }
            NoteOp::Replace(tree) => {
                if let Some(n) = self.plugin_note.as_mut() {
                    n.note.tree = std::sync::Arc::new(tree);
                }
            }
            NoteOp::Patch { node, tree } => {
                if let Some(n) = self.plugin_note.as_mut() {
                    let mut merged = (*n.note.tree).clone();
                    if client_plugin_view::apply_patch(&mut merged, &node, tree).is_ok() {
                        n.note.tree = std::sync::Arc::new(merged);
                    }
                }
            }
        }
        cx.notify();
    }

    /// Drops the plugin note and tells its plugin the view is closed.
    fn forget_plugin_note(&mut self, cx: &mut Context<Self>) {
        if let Some(n) = self.plugin_note.take() {
            crate::plugin_slash::PluginNotes::unregister(&n.note.view, cx);
            self.session.update(cx, |s, cx| {
                s.plugin_note_event(&n.note.view, client_plugin_view::ViewEvent::Closed, cx)
            });
            cx.notify();
        }
    }

    /// The note above the composer: the plugin's name and that only the
    /// user sees it, a Dismiss button, and the plugin's tree.
    fn render_plugin_note(
        &self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<gpui::AnyElement> {
        let n = self.plugin_note.as_ref()?;
        let theme = cx.theme();
        let colors = *theme.colors();
        let tokens = themes::parla_tokens(theme);
        let label = t!(cx, "slash-note-label", plugin = n.plugin.to_string()).into_owned();
        let dismiss = crate::controls::on_activate(
            crate::controls::button_small(
                "composer-plugin-note-dismiss",
                t!(cx, "slash-note-dismiss").into_owned(),
                crate::controls::ButtonKind::Secondary,
                &colors,
            )
            .debug_selector(|| "composer-plugin-note-dismiss".into())
            .flex_none(),
            cx,
            |this, _, cx| {
                this.forget_plugin_note(cx);
                this.refocus = true;
            },
        );
        let body =
            crate::plugin_view::render_tree(&n.note.tree, &n.ui, n.on_event.clone(), window, cx);
        Some(
            div()
                .id("composer-plugin-note")
                .debug_selector(|| "composer-plugin-note".into())
                .role(gpui::Role::Group)
                .aria_label(label.clone())
                .flex()
                .flex_col()
                .gap(metrics::SPACE_3)
                .mb(metrics::SPACE_3)
                .px(metrics::SPACE_5)
                .py(metrics::SPACE_4)
                .rounded(metrics::radius_md())
                .border_1()
                .border_color(tokens.border_subtle)
                .bg(colors.surface_background)
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(metrics::SPACE_4)
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .text_size(metrics::font_size_xs())
                                .text_color(tokens.text_subtle)
                                .child(label),
                        )
                        .child(dismiss),
                )
                .child(body)
                .into_any_element(),
        )
    }

    /// Opens the draft in the user's editor (the toolbar's "Open in editor"):
    /// it is written to a private temp file, and the composer is read-only
    /// until the editor exits, Done or Cancel. With no editor command it
    /// opens in the default text app and each save comes back.
    pub fn open_in_editor(&mut self, cx: &mut Context<Self>) {
        use crate::external_editor::{DraftFile, Launch, resolve, watch_file};
        if self.external.is_some() || self.session.read(cx).read_only() {
            return;
        }
        let Some(host) = crate::external_editor::host(cx) else {
            return;
        };
        let launch = resolve(&crate::live_settings::external_editor(cx), &*host.var);
        let original = self.composed(cx);
        let file = match DraftFile::create(&host.dir, &original.text) {
            Ok(f) => f,
            Err(e) => return self.editor_failed(e.to_string(), cx),
        };
        let (task, watch, exit) = match &launch {
            Launch::Wait(argv) => {
                let wait = match (host.spawn)(argv, file.path()) {
                    Ok(w) => w,
                    Err(e) => return self.editor_failed(e.to_string(), cx),
                };
                // The wait blocks on the editor process: its own thread, not
                // the executor's, and nothing polls.
                let (tx, rx) = futures::channel::oneshot::channel();
                run_waiter(wait, tx);
                use futures::FutureExt as _;
                let exit = rx.shared();
                let waiting = exit.clone();
                let task = cx.spawn(async move |this, cx| {
                    if waiting.await.is_ok() {
                        let _ = this.update(cx, |c, cx| c.finish_external(true, cx));
                    }
                });
                (task, None, Some(exit))
            }
            Launch::Watch => {
                let (watch, mut saves) = match watch_file(file.path()) {
                    Ok(w) => w,
                    Err(e) => return self.editor_failed(e.to_string(), cx),
                };
                match &host.open {
                    Some(open) => open(file.path()),
                    None => cx.open_with_system(file.path()),
                }
                let task = cx.spawn(async move |this, cx| {
                    use futures::StreamExt as _;
                    while saves.next().await.is_some() {
                        if this.update(cx, |c, cx| c.reload_external(cx)).is_err() {
                            break;
                        }
                    }
                });
                (task, Some(watch), None)
            }
        };
        // Menus over the draft close: it cannot change here meanwhile.
        self.popup = None;
        self.slash = None;
        self.link = None;
        self.drop_send_later();
        self.notice = None;
        self.external = Some(ExternalEdit {
            file,
            shown: SharedString::from(original.text.to_string()),
            joined: None,
            original,
            name: launch.editor_name().map(SharedString::from),
            _task: task,
            _watch: watch,
            exit,
        });
        cx.notify();
    }

    fn editor_failed(&mut self, error: String, cx: &mut Context<Self>) {
        self.notice = Some(Notice::EditorFailed(error));
        cx.notify();
    }

    /// The composer holds something of the user's that closing its window
    /// would lose: an edit, text, the link editor, an external editor, a paste
    /// waiting in the snippet dialog or too large to send, a clip, a plugin
    /// note with a text field, or a late editor result.
    pub fn holds_user_content(&self, cx: &App) -> bool {
        use crate::clip_recorder::RecorderState;
        self.editing().is_some()
            || self.link.is_some()
            || self
                .plugin_note
                .as_ref()
                .is_some_and(|n| n.ui.holds_input())
            || self.external.is_some()
            || self.snippet_offer.is_some()
            || self.oversized.is_some()
            || self.late.is_some()
            || !matches!(
                self.recorder.state,
                RecorderState::Idle | RecorderState::Failed(_)
            )
            || !self.draft_text(cx).text.trim().is_empty()
    }

    /// The draft is out in an external editor (the composer is read-only).
    pub fn external_editing(&self) -> bool {
        self.external.is_some()
    }

    /// The external editor's program name; `None` for the default text app
    /// or when no session is open.
    pub fn external_editor_name(&self) -> Option<String> {
        self.external.as_ref()?.name.as_ref().map(|n| n.to_string())
    }

    /// The draft as a host stores it (on switching away, closing, quitting):
    /// the text in the composer, or with an editor session open the file's
    /// latest save when the editor changed it (the composer itself still shows
    /// the text from before the edit). Read-only: the session stays.
    pub fn draft_text(&self, cx: &App) -> ComposedText {
        // The input shows the edited message: the draft is what it displaced.
        if self.editing.is_some() {
            return self
                .stash
                .clone()
                .unwrap_or_else(|| ComposedText::plain(""));
        }
        if let Some(ext) = &self.external
            && let Some(saved) = ext.saved()
            && saved != *ext.seen()
        {
            return ext.taken(&saved);
        }
        self.composed(cx)
    }

    /// [`Self::draft_text`] for a host that is about to replace or close this
    /// composer. An editor still open keeps its temp file: when it exits, its
    /// final text goes to the draft it came from (see
    /// [`ComposerSource::late_editor_draft`] and [`Self::take_late_edit`]),
    /// never into whatever the composer shows by then. The returned text is
    /// what the host must store.
    pub fn release_draft(&mut self, cx: &mut Context<Self>) -> ComposedText {
        let text = self.draft_text(cx);
        self.leave_external(text.clone(), None, cx);
        text
    }

    /// Shows the stored draft `d`. Until the user changes it there is nothing
    /// to store ([`Self::unsaved_draft`]).
    pub fn fill_draft(&mut self, d: &ComposedText, cx: &mut Context<Self>) {
        self.set_composed(d, cx);
        self.after = None;
        self.filled = FilledDraft {
            stored: d.clone(),
            shown: self.composed(cx),
        };
    }

    /// The host took the text elsewhere and stored it: nothing is left to
    /// store when this composer goes.
    pub fn mark_stored(&mut self, cx: &App) {
        let text = self.draft_text(cx);
        self.after = None;
        self.filled = FilledDraft {
            stored: text.clone(),
            shown: text,
        };
    }

    /// The draft (see [`Self::draft_text`]) when the user changed it since the
    /// composer was filled; `None` for an untouched one, which must not
    /// overwrite what another window stored.
    pub fn unsaved_draft(&self, cx: &App) -> Option<UnsavedDraft> {
        let text = self.draft_text(cx);
        (!same_draft(&text, &self.filled.shown)).then(|| UnsavedDraft {
            text: self.with_after(text),
            replaces: self.filled.stored.clone(),
        })
    }

    /// A pop-out of this draft stored `text` as it closed. A composer with
    /// text of its own, or an editor open, keeps showing that and stores
    /// `text` after it once it lets go; any other takes `text` as any draft
    /// stored elsewhere.
    pub fn keep_after(&mut self, text: &ComposedText, cx: &App) {
        if same_draft(text, &self.filled.stored) {
            return;
        }
        if self.editing.is_some()
            || self.external.is_some()
            || !same_draft(&self.draft_text(cx), &self.filled.shown)
        {
            self.after = (!blank_draft(text)).then(|| text.clone());
        }
    }

    /// Whether `stored` is the text [`Self::keep_after`] kept.
    pub fn keeps(&self, stored: &ComposedText) -> bool {
        self.after.as_ref().is_some_and(|a| same_draft(a, stored))
    }

    /// A pop-out that was filled with `stored` holds what [`Self::keep_after`]
    /// kept: it is no longer this composer's to add.
    pub fn drop_after(&mut self, stored: &ComposedText) {
        if self.after.as_ref().is_some_and(|a| same_draft(a, stored)) {
            self.after = None;
        }
    }

    /// `text`, a blank line, then what [`Self::keep_after`] kept. A blank
    /// `text` stays blank: the kept text is stored already.
    fn with_after(&self, text: ComposedText) -> ComposedText {
        let Some(kept) = &self.after else {
            return text;
        };
        if blank_draft(&text) {
            return text;
        }
        // Its own save, coming back: it holds both already.
        if same_draft(&text, kept) || kept.text.starts_with(&format!("{}\n\n", text.text)) {
            return kept.clone();
        }
        after(Some(&text), kept.clone())
    }

    /// [`Self::unsaved_draft`] for a host that is about to replace or close
    /// this composer (see [`Self::release_draft`]).
    pub fn release_unsaved(&mut self, cx: &mut Context<Self>) -> Option<UnsavedDraft> {
        let unsaved = self.unsaved_draft(cx);
        let kept = self.after.take();
        // What the store holds once the host has saved `unsaved`.
        let baseline = match (&unsaved, &kept) {
            (Some(u), _) if !blank_draft(&u.text) => u.text.clone(),
            (_, Some(kept)) => kept.clone(),
            (Some(u), None) => u.text.clone(),
            (None, None) => self.filled.stored.clone(),
        };
        self.leave_external(baseline, kept, cx);
        unsaved
    }

    /// An editor still open for the draft being left is kept, not dropped;
    /// editing a message has no draft to return to.
    fn leave_external(
        &mut self,
        baseline: ComposedText,
        kept: Option<ComposedText>,
        cx: &mut Context<Self>,
    ) {
        if self.editing.is_some() {
            self.external = None;
        } else {
            self.detach_external(baseline, kept, cx);
        }
    }

    /// Lets go of an editor session that is still open (Wait mode) and waits
    /// for its exit in a task of its own; only the file and the exit are kept,
    /// so the old editor can never end a newer session of this composer.
    /// `baseline` is the draft the host stored. A default-app session has no
    /// exit to wait for: its file is removed. The task ends, and the file
    /// goes, when the session is released (sign-out, account removal); on quit
    /// it stores the file once so the app does not leave without it.
    fn detach_external(
        &mut self,
        baseline: ComposedText,
        kept: Option<ComposedText>,
        cx: &mut Context<Self>,
    ) {
        use futures::future::{Either, select};
        let Some(ext) = self.external.take() else {
            return;
        };
        let changed = ext.saved().is_some_and(|s| s != *ext.seen());
        let ExternalEdit {
            file,
            original,
            shown,
            joined,
            exit,
            _task,
            _watch,
            ..
        } = ext;
        drop((_task, _watch));
        let Some(exit) = exit else {
            return;
        };
        let shown = match &joined {
            Some(j) => SharedString::from(j.file.clone()),
            None => shown,
        };
        // What the editor saves goes before what a closed pop-out stored.
        let joined = match kept {
            Some(kept) => {
                let mut j = joined.unwrap_or_else(|| Joined {
                    head: ComposedText::plain(""),
                    tail: ComposedText::plain(""),
                    file: shown.to_string(),
                    replaced: None,
                });
                j.tail = after(Some(&j.tail), kept);
                Some(j)
            }
            None => joined,
        };
        let parked = std::rc::Rc::new(ParkedEdit {
            file,
            original,
            shown,
            joined,
            changed,
        });
        let key = (
            self.conversation.clone(),
            self.reply_root.as_ref().map(|r| r.ts.clone()),
        );
        let park = self
            .session
            .update(cx, |s, cx| s.park_editor(&key.0, key.1.as_ref(), cx));
        let session = self.session.downgrade();
        let (ended, session_gone) = futures::channel::oneshot::channel::<()>();
        let app: &App = cx;
        let release = app.observe_release(&self.session, move |_, _| {
            let _ = ended.send(());
        });
        let quit = {
            let (parked, session, key, baseline) = (
                parked.clone(),
                session.clone(),
                key.clone(),
                baseline.clone(),
            );
            app.on_app_quit(move |cx| {
                let task = parked.edited(&baseline).and_then(|text| {
                    session
                        .update(cx, |s, cx| {
                            s.late_editor_store(
                                key.0.clone(),
                                key.1.clone(),
                                park,
                                baseline.clone(),
                                text,
                                cx,
                            )
                        })
                        .ok()
                });
                async move {
                    if let Some(task) = task {
                        task.await;
                    }
                }
            })
        };
        cx.spawn(async move |_, cx| {
            let _keep = (release, quit);
            if !matches!(select(exit, session_gone).await, Either::Left((Ok(()), _))) {
                return;
            }
            // `parked` (the file) lives until here.
            let Some(result) = parked.edited(&baseline) else {
                let _ = session.update(cx, |s, cx| {
                    s.unpark_editor(&key.0, key.1.as_ref(), park, cx)
                });
                return;
            };
            let _ = session.update(cx, |s, cx| {
                s.late_editor_draft(key.0, key.1, park, baseline, result, cx)
            });
        })
        .detach();
    }

    /// An editor that outlived its draft's composer exited with `result`.
    /// This composer takes it only while it shows `baseline` (the text stored
    /// when it left the draft; blank equals blank): anything typed since is
    /// newer. Another editor or the pre-send strip in the way keeps it pending
    /// (see [`Self::settle_late`]). `true` when taken now.
    pub fn take_late_edit(
        &mut self,
        baseline: &ComposedText,
        result: &ComposedText,
        cx: &mut Context<Self>,
    ) -> bool {
        self.late = None;
        if self.editing.is_some() || !same_draft(&self.composed(cx), baseline) {
            return false;
        }
        if self.external.is_some() || self.presend.is_some() {
            self.late = Some((baseline.clone(), result.clone()));
            return false;
        }
        self.set_composed(result, cx);
        true
    }

    /// The stored draft changed from `baseline` to `new` (another window,
    /// another device, a late load): the composer takes `new` while the user
    /// did not touch it or it still shows `baseline` (blank equals blank). A
    /// draft waiting behind a message edit is replaced there. Unlike
    /// [`Self::take_late_edit`] it leaves a pending late editor result alone
    /// and takes nothing while that result, an editor or the pre-send strip
    /// is in the way. `true` when taken.
    pub fn take_remote_edit(
        &mut self,
        baseline: &ComposedText,
        new: &ComposedText,
        cx: &mut Context<Self>,
    ) -> bool {
        let held = self.draft_text(cx);
        // The kept text changed where it is stored (a late save, a send).
        if self.after.as_ref().is_some_and(|a| same_draft(a, baseline))
            && !same_draft(new, &self.with_after(held.clone()))
        {
            self.after = (!blank_draft(new)).then(|| new.clone());
        }
        if same_draft(&held, new) {
            // This composer's own save, or the same text: it is stored now.
            self.after = None;
            self.filled = FilledDraft {
                stored: new.clone(),
                shown: held,
            };
            return false;
        }
        if !same_draft(&held, &self.filled.shown) && !same_draft(&held, baseline) {
            return false;
        }
        if self.editing.is_some() {
            self.stash = (!blank_draft(new)).then(|| new.clone());
            self.filled = FilledDraft {
                stored: new.clone(),
                shown: new.clone(),
            };
            return true;
        }
        if self.late.is_some() || self.external.is_some() || self.presend.is_some() {
            return false;
        }
        self.fill_draft(new, cx);
        true
    }

    /// The composer takes `both`: its own draft and `other`, the unsent text
    /// of another composer of the same draft, which goes first with
    /// `other_first`. The pre-send strip is dropped, as when the text is typed
    /// over, and a waiting late editor result gets `other` too.
    pub fn take_join(
        &mut self,
        other: &ComposedText,
        both: &ComposedText,
        other_first: bool,
        cx: &mut Context<Self>,
    ) {
        let held = self.draft_text(cx);
        if self.editing.is_some() || same_draft(&held, both) {
            self.take_remote_edit(&held, both, cx);
            return;
        }
        let shown = self.composed(cx);
        let late = self
            .late
            .take()
            .filter(|(baseline, _)| same_draft(&shown, baseline))
            .map(|(_, result)| {
                if other_first {
                    after(Some(other), result)
                } else {
                    after(Some(&result), other.clone())
                }
            });
        if !self.join_external(other, both, other_first, cx) {
            self.presend = None;
            self.fill_draft(both, cx);
            cx.notify();
        }
        if let Some(result) = late {
            self.late = Some((self.composed(cx), result));
            if self.external.is_none() {
                self.settle_late(cx);
            }
        }
    }

    /// [`Self::take_join`] with the draft out in an editor. The file is left
    /// alone, so `other` goes around whatever the editor saves. When `both` is
    /// just `other`, it replaces the file's text until the editor changes it
    /// (see [`Joined::replaced`]). `false` without an editor, or when there is
    /// nothing to add.
    pub fn join_external(
        &mut self,
        other: &ComposedText,
        both: &ComposedText,
        other_first: bool,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.editing.is_some() || same_draft(&self.draft_text(cx), both) {
            return false;
        }
        let Some(ext) = &mut self.external else {
            return false;
        };
        let file = ext.saved().unwrap_or_else(|| ext.seen().to_string());
        // A blank file has nothing to take the place of.
        let replaced = (same_draft(other, both) && !file.trim().is_empty()).then(|| file.clone());
        let blank = ComposedText::plain("");
        let (head, tail) = match ext.joined.take() {
            // A replacing text already holds what an earlier join added.
            Some(j) if !same_draft(other, both) => match other_first {
                true => (after(Some(other), j.head), j.tail),
                false => (j.head, after(Some(&j.tail), other.clone())),
            },
            _ => match other_first {
                true => (other.clone(), blank),
                false => (blank, other.clone()),
            },
        };
        ext.joined = Some(Joined {
            head,
            tail,
            file,
            replaced,
        });
        ext.shown = SharedString::from(both.text.to_string());
        self.fill_draft(both, cx);
        cx.notify();
        true
    }

    /// The stored draft was removed, but not by the user emptying it: `sent`
    /// is the text another window sent, `None` for a cleared cache. An
    /// untouched composer that shows the very text that was sent empties. Any
    /// other keeps its text, which counts as unsaved from here on, so leaving
    /// the composer stores it again.
    pub fn draft_dropped(&mut self, sent: Option<&ComposedText>, cx: &mut Context<Self>) {
        if let Some(sent) = sent {
            self.drop_after(sent);
        }
        let held = self.draft_text(cx);
        let was_sent = same_draft(&held, &self.filled.shown)
            && sent.is_some_and(|s| *s == held || *s == self.filled.stored);
        self.filled = FilledDraft::blank();
        if !was_sent {
            return;
        }
        if self.editing.is_some() {
            self.stash = None;
        } else if self.late.is_none() && self.external.is_none() && self.presend.is_none() {
            self.set_composed(&ComposedText::plain(""), cx);
        }
    }

    /// Tells the session that the text in the input goes out now, before the
    /// input is reset. What another window stored stays.
    fn draft_sent(&mut self, cx: &mut Context<Self>) {
        let sent = UnsavedDraft {
            text: self.composed(cx),
            replaces: std::mem::replace(&mut self.filled, FilledDraft::blank()).stored,
        };
        let (c, thread) = (self.conversation.clone(), self.thread_ts());
        self.session
            .update(cx, |s, cx| s.draft_sent(c, thread, sent, cx));
    }

    /// An editor or pre-send strip ended: a pending late result is taken when
    /// the draft still holds its baseline, otherwise it is dropped.
    fn settle_late(&mut self, cx: &mut Context<Self>) {
        if let Some((baseline, result)) = self.late.take() {
            self.take_late_edit(&baseline, &result, cx);
        }
    }

    /// The draft was deleted elsewhere: the composer empties and any editor
    /// session for it ends, so nothing brings the text back. A message being
    /// edited stays; the draft waiting behind it goes.
    pub fn discard_draft(&mut self, cx: &mut Context<Self>) {
        self.late = None;
        if self.editing.is_some() {
            self.stash = None;
            self.filled = FilledDraft::blank();
            return;
        }
        self.external = None;
        self.fill_draft(&ComposedText::plain(""), cx);
    }

    /// Takes a save of the watched file into the draft; the session stays.
    fn reload_external(&mut self, cx: &mut Context<Self>) {
        let Some(ext) = &self.external else { return };
        let Ok(edited) = ext.file.read() else { return };
        let text = crate::external_editor::returned_text(edited, &ext.original.text);
        if ext.joined.is_some() {
            if text != *ext.seen() {
                let both = ext.taken(&text);
                if let Some(ext) = &mut self.external {
                    if let Some(joined) = &mut ext.joined {
                        joined.file = text;
                    }
                    ext.shown = SharedString::from(both.text.to_string());
                }
                self.set_composed(&both, cx);
            }
            return;
        }
        if text != self.input.read(cx).composed_markup().0 {
            if let Some(ext) = &mut self.external {
                ext.shown = SharedString::from(text.clone());
            }
            self.set_text(text, cx);
        }
    }

    /// Ends the editor session: `apply` takes the file's text (Done, the
    /// editor quitting, Send); otherwise the draft goes back to how it was
    /// (Cancel). The temp file is removed either way.
    pub fn finish_external(&mut self, apply: bool, cx: &mut Context<Self>) {
        let Some(ext) = self.external.take() else {
            return;
        };
        let edited = apply
            .then(|| ext.file.read().ok())
            .flatten()
            .map(|t| crate::external_editor::returned_text(t, &ext.original.text));
        match (edited, &ext.joined) {
            // The composer already shows the joined text of this file.
            (Some(t), Some(j)) if j.file == t => {}
            (Some(t), Some(_)) => self.set_composed(&ext.taken(&t), cx),
            // Unchanged: keep the picked mentions and emoji as units.
            (Some(t), None) if *t != *ext.original.text => self.set_text(t, cx),
            // Cancel: a replacing text stays.
            (None, Some(j)) if j.replaced.is_some() => self.set_composed(&around(j, None), cx),
            (_, Some(j)) => self.set_composed(&around(j, Some(ext.original.clone())), cx),
            _ => self.set_composed(&ext.original.clone(), cx),
        }
        drop(ext);
        self.refocus = true;
        self.settle_late(cx);
        cx.notify();
    }

    /// The text input, for hosts that need its selection or composition state.
    pub fn input(&self) -> &Entity<TextInput> {
        &self.input
    }

    /// Switches reply mode on (`Some(root)`) or off.
    pub fn set_reply_root(&mut self, root: Option<MessageId>, cx: &mut Context<Self>) {
        if self.reply_root != root {
            // The line was about the thread that was left.
            self.typing = None;
        }
        self.reply_root = root;
        self.broadcast = false;
        cx.notify();
    }

    /// Puts the composer on the main pane's ground (`bg.app`) or on a panel's
    /// surface: its own ground matches the pane it sits in.
    pub fn set_app_ground(&mut self, app: bool, cx: &mut Context<Self>) {
        if self.app_ground != app {
            self.app_ground = app;
            cx.notify();
        }
    }

    /// The ground around the composer frame: the main pane's app ground or the
    /// panel surface it sits on.
    // design: allow the return type, not a literal: both arms are theme colours
    fn ground(&self, colors: &themes::ThemeColors) -> gpui::Hsla {
        if self.app_ground {
            colors.background
        } else {
            colors.surface_background
        }
    }

    /// Replaces the placeholder ("Reply…" in a panel, "Reply in thread" in the
    /// popped-out window); `None` goes back to the conversation's own.
    pub fn set_placeholder(&mut self, placeholder: Option<SharedString>, cx: &mut Context<Self>) {
        self.placeholder = placeholder;
        cx.notify();
    }

    /// The host's outer padding (top, right, bottom, left); a thread panel lays
    /// the composer out with its own.
    pub fn set_outer_pad(
        &mut self,
        pad: Option<(gpui::Pixels, gpui::Pixels, gpui::Pixels, gpui::Pixels)>,
        cx: &mut Context<Self>,
    ) {
        self.outer_pad = pad;
        cx.notify();
    }

    pub fn reply_root(&self) -> Option<&MessageId> {
        self.reply_root.as_ref()
    }

    /// Whether the reply will also be sent to the conversation.
    pub fn broadcast(&self) -> bool {
        self.broadcast
    }

    /// Replaces the draft text and moves the caret to its end.
    pub fn set_text(&mut self, text: String, cx: &mut Context<Self>) {
        self.quiet = true;
        self.quiet_slash = true;
        self.input
            .update(cx, |i, cx| i.set_composed_markup(&text, &[], cx));
        cx.notify();
    }

    /// Replaces the draft with `t`, its picked mentions, emoji and links as units.
    pub fn set_composed(&mut self, t: &ComposedText, cx: &mut Context<Self>) {
        self.quiet = true;
        self.quiet_slash = true;
        self.input
            .update(cx, |i, cx| i.set_composed_markup(&t.text, &t.spans, cx));
        cx.notify();
    }

    fn toggle_broadcast(&mut self, _: &ToggleBroadcast, _: &mut Window, cx: &mut Context<Self>) {
        // A picker has the focus: the hidden input must not take its keys.
        if self.picker_open() {
            return;
        }
        if self.reply_root.is_some() {
            self.broadcast = !self.broadcast;
            cx.notify();
        }
    }

    /// The message being edited, if the composer is in edit mode.
    pub fn editing(&self) -> Option<&MessageId> {
        self.editing.as_ref()
    }

    /// The conversation this composer sends to now (it changes when the
    /// main window's pane is reused for another conversation).
    pub fn conversation(&self) -> &ConversationId {
        &self.conversation
    }

    pub fn set_conversation(&mut self, c: ConversationId, cx: &mut Context<Self>) {
        if c != self.conversation {
            let left = self.draft_text(cx);
            self.leave_external(left, None, cx);
            self.conversation = c;
            self.scheduled_mark = crate::copy_feedback::schedule_key(&self.conversation);
            // The line was about the conversation that was left.
            self.typing = None;
            // The draft stored for the conversation that was left is the
            // stash (see `draft_text`); it must not surface in the new one.
            self.stash = None;
            self.reset(cx);
            self.filled = FilledDraft::blank();
            // Menus and notices belong to the conversation that was left.
            self.link = None;
            self.drop_send_later();
            self.emoji_picker = None;
            self._picker_subs.clear();
            self.close_gif_picker(cx);
            self.popup = None;
            self.dismissed = None;
            self.slash = None;
            self.slash_dismissed = false;
            self.slash_notice = None;
            // A running command ends unheard; its note was about the conversation left.
            self.plugin_slash = None;
            self.forget_plugin_note(cx);
            self.notice = None;
            self.snippet_offer = None;
            self.oversized = None;
            // A clip is recorded for the conversation it started in.
            self.discard_recorder(cx);
            cx.notify();
        }
    }

    /// The font family of code shown in the composer (a test hook).
    pub fn code_font(&self) -> &SharedString {
        &self.code_font
    }

    /// Sets the font family of code shown in the composer (the code font setting).
    pub fn set_code_font(&mut self, family: impl Into<SharedString>, cx: &mut Context<Self>) {
        self.code_font = family.into();
        cx.notify();
    }

    /// The emoji picker, while the emoji button's picker is open.
    pub fn emoji_picker(&self) -> Option<&Entity<crate::emoji_picker::EmojiPicker>> {
        self.emoji_picker.as_ref()
    }

    /// Opens the emoji picker, or closes it when it is open.
    pub fn toggle_emoji_picker(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        use crate::emoji_picker::{EmojiPicked, EmojiPicker, PickerDismissed};
        if self.emoji_picker.take().is_some() {
            self._picker_subs.clear();
            self.refocus = true;
            cx.notify();
            return;
        }
        let (custom, enabled, recent) = {
            let s = self.session.read(cx);
            (
                s.picker_custom_emoji(),
                s.capabilities().custom_emoji,
                s.recent_emoji(),
            )
        };
        let picker = cx.new(|cx| {
            let mut p = EmojiPicker::new(custom, enabled, cx);
            p.set_recent(recent, cx);
            p
        });
        self._picker_subs = vec![
            cx.subscribe(&picker, |this, _, ev: &EmojiPicked, cx| {
                this.insert_emoji(ev.0.clone(), cx);
            }),
            cx.subscribe(&picker, |this, _, _: &PickerDismissed, cx| {
                this.emoji_picker = None;
                this._picker_subs.clear();
                this.refocus = true;
                cx.notify();
            }),
        ];
        window.focus(&picker.focus_handle(cx), cx);
        self.emoji_picker = Some(picker);
        cx.notify();
    }

    /// Closes the picker for a press outside it, remembering that for the press's own handlers.
    fn close_emoji_picker_by_click(&mut self, cx: &mut Context<Self>) {
        if self.emoji_picker.take().is_none() {
            return;
        }
        self._picker_subs.clear();
        // Kept until the button's press: the root clears it at the start of
        // every press (`render`).
        self.picker_just_closed.closed(PickerKind::Emoji);
        self.refocus = true;
        cx.notify();
    }

    /// Turns the `:name:` the user just typed (the closing colon) into the
    /// custom emoji span or the standard emoji glyph. Pasting, `10:30:` and
    /// unknown codes stay text. True when it converted something.
    fn convert_typed_emoji(&mut self, cx: &mut Context<Self>) -> bool {
        let (typed, text, spans, caret, composing) = {
            let i = self.input.read(cx);
            // Most edits are not a typed closing colon: leave before copying anything.
            match (i.typed_range(), i.caret()) {
                (Some(t), Some(c)) if t.end == c && i.text()[..c].ends_with(':') => {}
                _ => return false,
            }
            (
                i.typed_range(),
                i.text().to_string(),
                i.spans().to_vec(),
                i.caret(),
                i.is_composing(),
            )
        };
        let (Some(typed), Some(caret)) = (typed, caret) else {
            return false;
        };
        if composing || typed.end != caret || !text[..caret].ends_with(':') {
            return false;
        }
        // The opening colon starts a word, as the `:` picker's trigger rule.
        let start = text[..caret]
            .char_indices()
            .rev()
            .find(|(_, c)| c.is_whitespace())
            .map_or(0, |(i, c)| i + c.len_utf8());
        let word = &text[start..caret];
        let Some(code) = word
            .strip_prefix(':')
            .and_then(|w| w.strip_suffix(':'))
            .filter(|c| {
                !c.is_empty()
                    && c.chars()
                        .all(|c| c.is_alphanumeric() || matches!(c, '_' | '+' | '-'))
            })
        else {
            return false;
        };
        // A picked span never reopens or converts: it is already a unit.
        if spans
            .iter()
            .any(|s| s.range.start < caret && start < s.range.end)
        {
            return false;
        }
        let custom = {
            let s = self.session.read(cx);
            (s.capabilities().custom_emoji && s.custom_emoji_image(code).is_some()).then(|| {
                EmojiRef {
                    shortcode: code.into(),
                    unicode: None,
                    skin_tone: None,
                }
            })
        };
        if let Some(e) = custom {
            let label = format!(":{}:", e.shortcode);
            self.input.update(cx, |i, cx| {
                i.insert_span(start..caret, &label, Inline::Emoji(e.clone()), cx)
            });
            self.session.update(cx, |s, cx| s.emoji_used(e, cx));
            cx.notify();
            return true;
        }
        let Some(glyph) = emojis::get_by_shortcode(code) else {
            return false;
        };
        let unicode: std::sync::Arc<str> = glyph.as_str().into();
        let e = EmojiRef {
            shortcode: code.into(),
            unicode: Some(unicode.clone()),
            skin_tone: None,
        };
        self.input
            .update(cx, |i, cx| i.replace_range(start..caret, &unicode, cx));
        self.session.update(cx, |s, cx| s.emoji_used(e, cx));
        cx.notify();
        true
    }

    /// Inserts `e` at the caret (or over the selection) and closes the picker: a
    /// standard emoji as its character, a custom one as a `:name:` token.
    fn insert_emoji(&mut self, e: EmojiRef, cx: &mut Context<Self>) {
        self.emoji_picker = None;
        self._picker_subs.clear();
        let range = self.input.read(cx).selection().range();
        self.input.update(cx, |i, cx| match &e.unicode {
            Some(u) => i.replace_range(range, u, cx),
            None => i.insert_span(
                range,
                &format!(":{}:", e.shortcode),
                Inline::Emoji(e.clone()),
                cx,
            ),
        });
        self.session.update(cx, |s, cx| s.emoji_used(e, cx));
        self.refocus = true;
        cx.notify();
    }

    /// Whether the emoji or GIF picker has the focus.
    fn picker_open(&self) -> bool {
        self.emoji_picker.is_some() || self.gif_picker.is_some()
    }

    /// Whether the GIF button shows: a source is installed, the composer is
    /// composing (not editing) and, in upload mode, the provider takes files.
    fn gif_button_shown(&self, cx: &App) -> bool {
        if self.editing.is_some() || !crate::gif_picker::enabled(cx) {
            return false;
        }
        let upload = cx
            .try_global::<settings::SettingsStore>()
            .is_some_and(|s| s.current().gifs.send_as == settings::GifSendAs::Upload);
        !upload || self.session.read(cx).capabilities().files
    }

    /// The GIF picker, while it is open.
    pub fn gif_picker(&self) -> Option<&Entity<GifPickerView>> {
        self.gif_picker.as_ref()
    }

    /// Opens the GIF picker, or closes it when it is open.
    pub fn toggle_gif_picker(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.gif_picker.take().is_some() {
            self._gif_subs.clear();
            crate::gif_picker::notify_closed(cx);
            self.refocus = true;
            cx.notify();
            return;
        }
        self.open_gif_picker(window, None, cx);
    }

    /// Opens the GIF picker on the active provider tab, closing the emoji one.
    /// `query` pre-fills the search (`/gif <query>`).
    fn open_gif_picker(
        &mut self,
        window: &mut Window,
        query: Option<String>,
        cx: &mut Context<Self>,
    ) {
        if self.editing.is_some() || !crate::gif_picker::enabled(cx) {
            return;
        }
        if self.emoji_picker.take().is_some() {
            self._picker_subs.clear();
        }
        let picker = cx.new(|cx| match query {
            Some(query) => GifPickerView::new_with_query(cx, query),
            None => GifPickerView::new(cx),
        });
        self._gif_subs = vec![
            cx.subscribe(&picker, |this, _, ev: &GifPicked, cx| {
                this.on_gif_picked(ev.item.clone(), ev.mode, cx)
            }),
            cx.subscribe(&picker, |this, _, _: &GifPickerDismissed, cx| {
                this.close_gif_picker(cx);
                this.refocus = true;
                cx.notify();
            }),
        ];
        window.focus(&picker.read(cx).search_focus(cx), cx);
        self.gif_picker = Some(picker);
        cx.notify();
    }

    /// Closes the picker for a press outside it, remembering that for the press's own handlers.
    fn close_gif_picker_by_click(&mut self, cx: &mut Context<Self>) {
        if self.gif_picker.take().is_none() {
            return;
        }
        self._gif_subs.clear();
        crate::gif_picker::notify_closed(cx);
        // Kept until the button's press: the root clears it at the start of
        // every press (`render`).
        self.picker_just_closed.closed(PickerKind::Gif);
        self.refocus = true;
        cx.notify();
    }

    /// Drops the GIF picker and lets the source go idle.
    fn close_gif_picker(&mut self, cx: &mut Context<Self>) {
        if self.gif_picker.take().is_none() {
            return;
        }
        self._gif_subs.clear();
        crate::gif_picker::notify_closed(cx);
    }

    fn on_gif_picked(&mut self, item: GifItem, mode: GifPickMode, cx: &mut Context<Self>) {
        self.close_gif_picker(cx);
        if let Some(path) = item.local.clone() {
            self.pick_local_gif(path, mode, cx);
            self.refocus = true;
            cx.notify();
            return;
        }
        match mode {
            GifPickMode::Insert => self.insert_gif_link(&item, cx),
            GifPickMode::Send => self.send_gif(&item, cx),
        }
        self.refocus = true;
        cx.notify();
    }

    /// A GIF from the user's folder has no link: Insert attaches the file to
    /// the draft, Send uploads only that file as a message of its own and
    /// leaves the draft's text and attachments as they are.
    fn pick_local_gif(
        &mut self,
        path: std::path::PathBuf,
        mode: GifPickMode,
        cx: &mut Context<Self>,
    ) {
        if self.editing.is_some() || self.session.read(cx).read_only() {
            return;
        }
        match mode {
            GifPickMode::Insert => self.attach_paths(vec![path], cx),
            GifPickMode::Send => {
                let (c, thread) = (self.conversation.clone(), self.thread_ts());
                self.session
                    .update(cx, |s, cx| s.send_local_file(c, thread, path, cx));
            }
        }
    }

    /// Puts the GIF's link into the draft at the caret, with a separating space
    /// or newline when the text around it needs one.
    fn insert_gif_link(&mut self, item: &GifItem, cx: &mut Context<Self>) {
        let range = self.input.read(cx).selection().range();
        let (before, after) = {
            let text = self.input.read(cx).text();
            (
                text[..range.start].chars().next_back(),
                text[range.end..].chars().next(),
            )
        };
        let mut link = String::new();
        if before.is_some_and(|c| !c.is_whitespace()) {
            link.push(' ');
        }
        link.push_str(&item.full_url);
        if after.is_some_and(|c| !c.is_whitespace()) {
            link.push(' ');
        }
        self.input
            .update(cx, |i, cx| i.replace_range(range, &link, cx));
    }

    /// Sends the GIF as a message of its own, through the composer's normal
    /// submit path, leaving the draft text as it is.
    fn send_gif(&mut self, item: &GifItem, cx: &mut Context<Self>) {
        if self.editing.is_some() {
            self.insert_gif_link(item, cx);
            return;
        }
        let upload = cx
            .try_global::<settings::SettingsStore>()
            .is_some_and(|s| s.current().gifs.send_as == settings::GifSendAs::Upload)
            && self.session.read(cx).capabilities().files;
        if upload {
            let (c, thread) = (self.conversation.clone(), self.thread_ts());
            let taken = self
                .session
                .update(cx, |s, cx| s.send_gif_upload(c, thread, item, true, cx));
            if taken {
                self.broadcast = false;
                return;
            }
        }
        let body = ComposedText::plain(item.full_url.as_ref());
        let ev = match self.reply_root.clone() {
            Some(root) => ComposerEvent::SubmitReply {
                root,
                body,
                broadcast: std::mem::take(&mut self.broadcast),
            },
            None => ComposerEvent::Submit { body },
        };
        cx.emit(ev);
    }

    /// `/gif <query>`: opens the picker on the query, without reaching the
    /// provider as a slash command. False when the line is another command.
    fn run_gif_command(&mut self, line: &str, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(rest) = line.trim_start().strip_prefix('/') else {
            return false;
        };
        let name_len = rest.find(char::is_whitespace).unwrap_or(rest.len());
        if !rest[..name_len].eq_ignore_ascii_case("gif") {
            return false;
        }
        if !crate::gif_picker::enabled(cx) {
            return false;
        }
        let query = rest[name_len..].trim().to_string();
        self.reset(cx);
        self.open_gif_picker(window, Some(query), cx);
        cx.notify();
        true
    }

    /// Enters edit mode on `id` with its current `text`.
    pub fn begin_edit(&mut self, id: MessageId, text: String, cx: &mut Context<Self>) {
        // The draft waits while the edit is open; moving from one edit to
        // another keeps the draft that was there first.
        if self.editing.is_none() {
            let draft = self.composed(cx);
            self.stash = (!draft.text.trim().is_empty()).then_some(draft);
        }
        let composed = self.session.read(cx).decode(&text);
        self.set_composed(&composed, cx);
        self.edit_original = trimmed_body(&composed);
        self.editing = Some(id.clone());
        cx.emit(ComposerEvent::EditingChanged(Some(id)));
        cx.notify();
    }

    /// Wires a timeline's `EditRequested` into edit mode (subscribe from the host view).
    pub fn handle_timeline_event(&mut self, ev: &TimelineEvent, cx: &mut Context<Self>) {
        match ev {
            TimelineEvent::EditRequested { id, text } => {
                self.begin_edit(id.clone(), text.clone(), cx);
            }
            TimelineEvent::DeleteRequested { .. }
            | TimelineEvent::DeleteFileRequested { .. }
            | TimelineEvent::ForwardRequested { .. }
            | TimelineEvent::DeleteCancelled
            | TimelineEvent::ControlConfirmRequested { .. }
            | TimelineEvent::OpenThread(_)
            | TimelineEvent::OpenThreadInSplit(_)
            | TimelineEvent::OpenInNewWindow(_) => {}
        }
    }

    /// Puts back the comment of a failed upload whose files were all removed, before whatever
    /// was typed since.
    fn take_restored_text(&mut self, cx: &mut Context<Self>) {
        let (c, thread) = (self.conversation.clone(), self.thread_ts());
        if !self.session.read(cx).has_restored_text(&c, thread.as_ref()) {
            return;
        }
        let Some(text) = self
            .session
            .update(cx, |s, _| s.take_restored_text(&c, thread.as_ref()))
        else {
            return;
        };
        let now = self.composed(cx).text.to_string();
        let merged = if now.trim().is_empty() {
            text
        } else {
            [text, now].join("\n")
        };
        self.set_text(merged, cx);
    }

    fn reset(&mut self, cx: &mut Context<Self>) {
        self.presend = None;
        self.late = None;
        self.input
            .update(cx, |i, cx| i.set_composed_markup("", &[], cx));
        self.edit_original = None;
        // Leaving an edit gives the draft it displaced back.
        if self.editing.take().is_some() {
            if let Some(draft) = self.stash.take() {
                self.set_composed(&draft, cx);
            }
            cx.emit(ComposerEvent::EditingChanged(None));
        }
    }

    /// Leaves edit mode without saving (Esc, the strip's Cancel).
    fn cancel_edit(&mut self, cx: &mut Context<Self>) {
        self.reset(cx);
        cx.emit(ComposerEvent::Cancel);
        cx.notify();
    }

    fn key_context(send_key: settings::SendKey, id: gpui::EntityId) -> gpui::KeyContext {
        let mut ctx = gpui::KeyContext::default();
        ctx.add(KEY_CONTEXT);
        // Tells this composer from another one when the focus moves (`move_focus`).
        ctx.set(SCOPE_KEY, id.as_u64().to_string());
        if send_key == settings::SendKey::CmdEnter {
            ctx.add(CMD_ENTER_CONTEXT);
        }
        ctx
    }

    /// The hint the footer shows when nothing is staged: the edit hint while
    /// editing a message, the send-key pair otherwise.
    pub fn footer_hint(&self) -> &SharedString {
        self.footer_glyphs().text()
    }

    /// The footer hint with its icons and spoken label, built when settings
    /// change, never per render.
    fn footer_glyphs(&self) -> &crate::keycap::Glyphs {
        if self.editing.is_some() {
            &self.edit_key_hint
        } else {
            &self.key_hint
        }
    }

    /// "⏎ send · ⇧⏎ new line", or the Cmd-Enter pair, per send key setting;
    /// while `editing`, "esc to cancel · enter to save" (the MessageStates board).
    fn key_hint(send_key: settings::SendKey, editing: bool, cx: &App) -> crate::keycap::Glyphs {
        use crate::keycap::{RETURN, SHIFT_RETURN};
        let cmd = if cfg!(target_os = "macos") {
            t!(cx, "composer-key-cmd-enter-mac").into_owned()
        } else {
            t!(cx, "composer-key-cmd-enter").into_owned()
        };
        if editing {
            let save = match send_key {
                settings::SendKey::Enter => t!(cx, "composer-key-enter").into_owned(),
                settings::SendKey::CmdEnter => cmd,
            };
            return crate::keycap::Glyphs::new(
                t!(cx, "composer-edit-key-hint", save = save.as_str()).into_owned(),
                cx,
            );
        }
        let (send, newline) = match send_key {
            settings::SendKey::Enter => (RETURN.to_string(), SHIFT_RETURN),
            settings::SendKey::CmdEnter => (cmd, RETURN),
        };
        crate::keycap::Glyphs::new(
            t!(
                cx,
                "composer-key-hint",
                send = send.as_str(),
                // A placeable, so the en-XA pseudo-locale keeps the separator
                // between the two padded fragments, not inside the first.
                dot = "·",
                newline = newline
            )
            .into_owned(),
            cx,
        )
    }

    fn send(&mut self, _: &Send, window: &mut Window, cx: &mut Context<Self>) {
        self.submit(false, window, cx);
    }

    /// Enter while Cmd-Enter sends: it still drives an open menu or ends an IME
    /// composition, otherwise it makes a newline.
    fn plain_enter(&mut self, _: &PlainEnter, window: &mut Window, cx: &mut Context<Self>) {
        self.submit(true, window, cx);
    }

    /// Send, or with `plain_enter` the Enter-key variant (see [`Self::plain_enter`]).
    fn submit(&mut self, plain_enter: bool, window: &mut Window, cx: &mut Context<Self>) {
        let s = self.session.read(cx);
        if s.read_only() || s.must_join(&self.conversation) {
            return;
        }
        // A button of the link card has the focus: Enter is the button's.
        if self.link_card_focus.contains_focused(window, cx) {
            cx.propagate();
            return;
        }
        // Sending ends an editor session with the file's latest text.
        if self.external.is_some() {
            self.late = None;
            self.finish_external(true, cx);
        }
        if let Some(st) = &self.send_later {
            if st.custom.is_some() {
                self.submit_custom(cx);
            } else {
                let ix = st.selected;
                self.choose_send_later(ix, window, cx);
            }
            return;
        }
        if self.accept(cx) {
            return;
        }
        // Enter in the open language list picks the highlighted language.
        if self.pick_language(window, cx) {
            return;
        }
        // Enter inside the offer shares the snippet; in the message box it sends as usual.
        if self
            .snippet_offer
            .as_ref()
            .is_some_and(|o| o.focus.contains_focused(window, cx))
        {
            self.create_snippet(cx);
            return;
        }
        if self.link.is_some() {
            // Enter in a field saves; on the Save or Cancel button it is theirs.
            if self.focused_field(window, cx).is_some() {
                self.save_link(cx);
            } else {
                cx.propagate();
            }
            return;
        }
        if let Some(m) = &self.slash {
            // Enter on a partly typed name completes it; on a whole name it runs the command.
            let typed = slash_menu::query(self.input.read(cx).text()).unwrap_or("");
            if m.items
                .get(m.selected)
                .is_some_and(|e| !e.name.eq_ignore_ascii_case(typed))
            {
                self.accept_slash(cx);
                return;
            }
        }
        // Enter that ends an IME composition commits it; it does not send.
        if self.input.read(cx).is_composing() {
            self.input.update(cx, |i, cx| i.commit_composition(cx));
            return;
        }
        if plain_enter {
            self.newline(&Newline, window, cx);
            return;
        }
        let body = self.body(cx);
        // `/shrug [text]` is the text with a shrug after it: an ordinary message from here on.
        let shrug = body
            .as_ref()
            .filter(|_| self.editing.is_none())
            .and_then(slash_menu::expand_shrug);
        let is_shrug = shrug.is_some();
        let body = shrug.or(body);
        // A command is a command even with files staged; it never becomes the files' comment.
        if self.editing.is_none()
            && let Some(b) = &body
            && b.text.starts_with('/')
            && !is_shrug
        {
            let line = b.text.to_string();
            if self.run_gif_command(&line, window, cx) {
                return;
            }
            let b = b.clone();
            self.run_slash(&b, cx);
            return;
        }
        if self.editing.is_none() {
            let staged = self.staged_files(cx);
            // Send waits for files that are still going out.
            if staged
                .iter()
                .any(|f| matches!(f.state, StagedState::Uploading(_)))
            {
                return;
            }
            // Files ready on the draft go out with the text as their comment; the text may be empty.
            if staged.iter().any(|f| f.state == StagedState::Ready) {
                let text = body.map(|b| ComposerSource::encode(self.session.read(cx), &b));
                let accepted = self.session.read(cx).can_upload();
                let (c, thread) = (self.conversation.clone(), self.thread_ts());
                self.session
                    .update(cx, |s, cx| s.send_staged(c, thread, text, cx));
                // When the session refuses (offline) it says why and the draft stays as typed.
                if accepted {
                    // The files carry no broadcast; the toggle does not outlive the reply.
                    self.broadcast = false;
                    self.draft_sent(cx);
                    self.reset(cx);
                }
                cx.notify();
                return;
            }
        }
        let Some(body) = body else {
            return;
        };
        // An edit that changes nothing leaves the message alone: no update, so no token is rewritten.
        if self.editing.is_some() && self.edit_original.as_ref() == Some(&body) {
            self.cancel_edit(cx);
            return;
        }
        // Plugins check the draft first; it goes out when they find nothing.
        if self.start_presend(cx) {
            return;
        }
        self.emit_body(body, cx);
    }

    /// Sends `body`: the edit, the reply or the message the composer is in.
    fn emit_body(&mut self, body: ComposedText, cx: &mut Context<Self>) {
        let ev = match (self.editing.clone(), self.reply_root.clone()) {
            (Some(id), _) => ComposerEvent::SubmitEdit { id, body },
            (None, Some(root)) => ComposerEvent::SubmitReply {
                root,
                body,
                broadcast: std::mem::take(&mut self.broadcast),
            },
            (None, None) => ComposerEvent::Submit { body },
        };
        // An edit sends the message, not the draft waiting behind it.
        if self.editing.is_none() {
            self.draft_sent(cx);
        }
        self.reset(cx);
        cx.emit(ev);
        cx.notify();
    }

    /// Asks the session's pre-send checks about the draft. Returns whether
    /// they run (the send then waits for them); `false` when no plugin
    /// checks drafts. A second Send while they run does nothing more.
    fn start_presend(&mut self, cx: &mut Context<Self>) -> bool {
        if matches!(self.presend, Some(Presend::Checking { .. })) {
            return true;
        }
        // Checked as shown: the finding ranges are replaced in the shown text.
        let text = self.input.read(cx).text().to_owned();
        let Some(task) = self.session.update(cx, |s, cx| s.presend_check(&text, cx)) else {
            return false;
        };
        let task = cx.spawn(async move |this, cx| {
            let findings = task.await;
            this.update(cx, |this, cx| this.presend_done(findings, cx))
                .ok();
        });
        self.presend = Some(Presend::Checking { text, _task: task });
        true
    }

    /// The checks answered: the draft goes out when they found nothing,
    /// otherwise the strip shows their findings. A draft edited meanwhile
    /// has already dropped them.
    fn presend_done(
        &mut self,
        findings: Vec<crate::presend::PresendFinding>,
        cx: &mut Context<Self>,
    ) {
        let Some(Presend::Checking { text, .. }) = self.presend.take() else {
            return;
        };
        if text != self.input.read(cx).text() {
            return;
        }
        if findings.is_empty() {
            self.send_unchecked(cx);
        } else {
            self.presend = Some(Presend::Found { text, findings });
            cx.notify();
        }
    }

    /// Sends the draft as it is, without checks (Send anyway, or after
    /// checks that found nothing).
    pub fn send_unchecked(&mut self, cx: &mut Context<Self>) {
        self.presend = None;
        self.late = None;
        let Some(body) = self.body(cx) else {
            cx.notify();
            return;
        };
        self.emit_body(body, cx);
    }

    /// Fix: the first finding's replacement goes into the draft; the strip
    /// moves on to the next finding, or closes after the last.
    fn presend_fix(&mut self, cx: &mut Context<Self>) {
        let Some(Presend::Found { text, findings }) = &self.presend else {
            return;
        };
        let Some((fixed, rest)) = crate::presend::apply_fix(text, findings, 0) else {
            return;
        };
        let range = findings[0].range.clone();
        let with = findings[0].fix.clone().unwrap_or_default();
        self.presend = (!rest.is_empty()).then(|| Presend::Found {
            text: fixed,
            findings: rest,
        });
        self.input
            .update(cx, |i, cx| i.replace_range(range, &with, cx));
        self.refocus = true;
        cx.notify();
    }

    /// Shows `note` of `plugin` above the composer, as if a slash command
    /// had just returned it (tests and visual scenarios).
    pub fn show_plugin_note(
        &mut self,
        plugin: SharedString,
        note: crate::plugin_slash::PluginNote,
        cx: &mut Context<Self>,
    ) {
        self.set_plugin_note(plugin, note, cx);
        cx.notify();
    }

    /// Shows `findings` for the draft as it is now, as if the checks had
    /// just answered (tests and visual scenarios).
    pub fn show_presend(
        &mut self,
        findings: Vec<crate::presend::PresendFinding>,
        cx: &mut Context<Self>,
    ) {
        let text = self.input.read(cx).text().to_owned();
        self.presend = (!findings.is_empty()).then_some(Presend::Found { text, findings });
        cx.notify();
    }

    /// Edit: the strip closes and the draft keeps the focus.
    fn presend_edit(&mut self, cx: &mut Context<Self>) {
        self.presend = None;
        self.settle_late(cx);
        self.refocus = true;
        cx.notify();
    }

    /// The colour Send is painted on, part way while it crossfades.
    #[doc(hidden)]
    // design: allow a return type, not a colour literal
    pub fn send_ground(&self) -> gpui::Hsla {
        self.send_ground
    }

    /// The strip's line for the first finding ("<message> · from <plugin>
    /// plugin"), while findings show.
    pub fn presend_text(&self, cx: &App) -> Option<String> {
        let Some(Presend::Found { findings, .. }) = &self.presend else {
            return None;
        };
        let f = findings.first()?;
        let from = t!(cx, "composer-presend-from", plugin = f.plugin.to_string());
        Some([f.message.as_ref(), from.as_ref()].join(" · "))
    }

    /// Opens the Send later menu for the text in the field. Nothing opens for
    /// an empty field, an edit, a reply or a slash command.
    pub fn open_send_later(&mut self, cx: &mut Context<Self>) {
        if self.editing.is_some() || self.reply_root.is_some() {
            return;
        }
        let Some(body) = self.body(cx) else {
            return;
        };
        if body.text.starts_with('/') {
            return;
        }
        if self.send_later_refused(cx) {
            return;
        }
        let cfg = self.session.read(cx).send_later(cx);
        let now = crate::now(cx).to_zoned_datetime(cfg.zone.clone());
        self.popup = None;
        self.slash = None;
        self.send_later = Some(SendLaterState {
            choices: crate::send_later::preset_choices(&cfg.presets, &now),
            selected: 0,
            custom: None,
        });
        self.sync_intercept(cx);
        cx.notify();
    }

    /// Files kept as bytes in memory (the browser app) cannot wait for a
    /// schedule: say so and keep the text.
    fn send_later_refused(&mut self, cx: &mut Context<Self>) -> bool {
        if !self.session.read(cx).picks_files() || self.staged_files(cx).is_empty() {
            return false;
        }
        self.notice = Some(Notice::SendLaterFiles);
        cx.notify();
        true
    }

    pub fn send_later_open(&self) -> bool {
        self.send_later.is_some()
    }

    /// The rows of the open Send later menu: the presets with their times in
    /// the schedule zone, then "Custom...".
    pub fn send_later_rows(&self, cx: &App) -> Option<Vec<SendLaterRow>> {
        let cfg = self.session.read(cx).send_later(cx);
        self.send_later_rows_with(&cfg, cx)
    }

    fn send_later_rows_with(
        &self,
        cfg: &crate::send_later::SendLaterConfig,
        cx: &App,
    ) -> Option<Vec<SendLaterRow>> {
        let st = self.send_later.as_ref()?;
        let now = crate::now(cx).as_second();
        let l = cx.localizer();
        let mut rows: Vec<SendLaterRow> = st
            .choices
            .iter()
            .map(|c| SendLaterRow {
                label: crate::send_later::preset_label(&c.preset, c.at, cfg, l),
                icon: crate::send_later::preset_icon(&c.preset),
                // A preset that names a time shows the date; one that only
                // offsets from now ("in 2h") needs the time of day too.
                detail: if crate::send_later::preset_names_time(&c.preset) {
                    crate::send_later::date_label(c.at, cfg, l)
                } else {
                    Some(crate::send_later::time_label(c.at, cfg, l))
                },
                at: Some(c.at),
                disabled: (c.at > now + domain::MAX_AHEAD_DAYS * 86_400).then(|| {
                    t!(l, "send-later-too-far", days = domain::MAX_AHEAD_DAYS).into_owned()
                }),
            })
            .collect();
        rows.push(SendLaterRow {
            label: t!(l, "send-later-custom").into_owned(),
            icon: crate::icon::IconName::Calendar,
            detail: None,
            at: None,
            disabled: None,
        });
        Some(rows)
    }

    /// The "Schedule locally" note, when the provider cannot schedule this message.
    pub fn send_later_local_label(&self, cx: &App) -> Option<String> {
        let cfg = self.session.read(cx).send_later(cx);
        self.send_later_local_label_with(&cfg, cx)
    }

    fn send_later_local_label_with(
        &self,
        cfg: &crate::send_later::SendLaterConfig,
        cx: &App,
    ) -> Option<String> {
        self.send_later.as_ref()?;
        crate::send_later::needs_local(false, cfg.server)
            .then(|| t!(cx, "send-later-local").into_owned())
    }

    /// Schedules at row `ix` of the menu (the last row opens the custom fields).
    pub fn choose_send_later(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(st) = &self.send_later else {
            return;
        };
        if let Some(c) = st.choices.get(ix) {
            let at = c.at;
            let now = crate::now_secs(cx);
            if at > now + domain::MAX_AHEAD_DAYS * 86_400 {
                return;
            }
            self.emit_schedule(at, cx);
        } else {
            self.begin_custom(window, cx);
        }
    }

    fn begin_custom(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let cfg = self.session.read(cx).send_later(cx);
        let now = crate::now(cx).to_zoned_datetime(cfg.zone);
        let (d, t) = crate::datetime_picker::default_fields(&now);
        let date = cx.new(TextInput::new);
        let time = cx.new(TextInput::new);
        date.update(cx, |i, cx| i.set_text(&d, cx));
        time.update(cx, |i, cx| i.set_text(&t, cx));
        let view = crate::datetime_picker::view_month(&d, now.date());
        // Typing in a field repaints the check line.
        let subs = vec![
            cx.observe(&date, |_, _, cx| cx.notify()),
            cx.observe(&time, |_, _, cx| cx.notify()),
        ];
        let focus = time.read(cx).focus_handle(cx);
        if let Some(st) = &mut self.send_later {
            st.custom = Some(CustomFields {
                date,
                time,
                view,
                _subs: subs,
            });
        }
        window.focus(&focus, cx);
        cx.notify();
    }

    /// What the custom fields say, while they are open.
    pub fn custom_check(&self, cx: &App) -> Option<crate::CustomCheck> {
        let cfg = self.session.read(cx).send_later(cx);
        self.custom_check_with(&cfg, cx)
    }

    fn custom_check_with(
        &self,
        cfg: &crate::send_later::SendLaterConfig,
        cx: &App,
    ) -> Option<crate::CustomCheck> {
        let c = self.send_later.as_ref()?.custom.as_ref()?;
        let now = crate::now(cx).to_zoned_datetime(cfg.zone.clone());
        Some(crate::check_custom(
            c.date.read(cx).text(),
            c.time.read(cx).text(),
            &now,
        ))
    }

    pub fn set_custom(&mut self, date: &str, time: &str, cx: &mut Context<Self>) {
        let view = crate::datetime_picker::parse_date(date).map(|d| (d.year(), d.month()));
        if let Some(c) = self.send_later.as_mut().and_then(|s| s.custom.as_mut()) {
            c.date.update(cx, |i, cx| i.set_text(date, cx));
            c.time.update(cx, |i, cx| i.set_text(time, cx));
            if let Some(v) = view {
                c.view = v;
            }
        }
    }

    /// The month the custom calendar shows, while it is open.
    pub fn custom_view(&self) -> Option<(i16, i8)> {
        self.send_later.as_ref()?.custom.as_ref().map(|c| c.view)
    }

    /// Picks `date` on the custom calendar.
    fn pick_day(&mut self, date: jiff::civil::Date, cx: &mut Context<Self>) {
        if let Some(c) = self.send_later.as_mut().and_then(|s| s.custom.as_mut()) {
            c.date.update(cx, |i, cx| i.set_text(&date.to_string(), cx));
            c.view = (date.year(), date.month());
            cx.notify();
        }
    }

    /// Moves the custom calendar by `delta` months.
    fn shift_calendar(&mut self, delta: i8, cx: &mut Context<Self>) {
        if let Some(c) = self.send_later.as_mut().and_then(|s| s.custom.as_mut()) {
            c.view = crate::datetime_picker::shift_month(c.view.0, c.view.1, delta);
            cx.notify();
        }
    }

    /// Schedules at the custom time when it is valid; otherwise the fields
    /// stay open with the reason shown.
    pub fn submit_custom(&mut self, cx: &mut Context<Self>) {
        if let Some(crate::CustomCheck::Ok(at)) = self.custom_check(cx) {
            self.emit_schedule(at, cx);
        }
    }

    fn emit_schedule(&mut self, post_at: i64, cx: &mut Context<Self>) {
        let Some(body) = self.body(cx) else {
            return;
        };
        self.drop_send_later();
        self.sync_intercept(cx);
        if self.send_later_refused(cx) {
            return;
        }
        self.draft_sent(cx);
        self.reset(cx);
        cx.emit(ComposerEvent::Schedule { body, post_at });
        crate::copy_feedback::succeed(self.scheduled_mark.clone(), cx);
        cx.notify();
    }

    fn drop_send_later(&mut self) -> bool {
        let Some(menu) = self.send_later.take() else {
            return false;
        };
        self.send_later_gone = Some(menu);
        true
    }

    fn close_send_later(&mut self, cx: &mut Context<Self>) -> bool {
        if !self.drop_send_later() {
            return false;
        }
        self.sync_intercept(cx);
        self.refocus = true;
        cx.notify();
        true
    }

    fn send_later_action(&mut self, _: &SendLater, window: &mut Window, cx: &mut Context<Self>) {
        // A picker has the focus: the hidden input must not take its keys.
        if self.picker_open() {
            return;
        }
        if self.send_later.is_some() {
            self.close_send_later(cx);
        } else {
            self.open_send_later(cx);
            // A click on the button moved focus away: the menu's keys need the field.
            let focus = self.input.read(cx).focus_handle(cx);
            window.focus(&focus, cx);
        }
    }

    fn newline(&mut self, _: &Newline, window: &mut Window, cx: &mut Context<Self>) {
        // A picker has the focus: the hidden input must not take its keys.
        if self.picker_open() {
            return;
        }
        if self.focused_field(window, cx).is_some() {
            return;
        }
        // A button of the composer has the focus: the newline is not for the
        // message box, whatever key is bound to it.
        if !self.input.read(cx).focus_handle(cx).is_focused(window) {
            return;
        }
        self.input.update(cx, |i, cx| i.insert_newline(cx));
    }

    fn edit_last(&mut self, _: &EditLast, window: &mut Window, cx: &mut Context<Self>) {
        // A picker has the focus: the hidden input must not take its keys.
        if self.picker_open() {
            return;
        }
        if self.step_language(-1, cx) {
            return;
        }
        if self.focused_field(window, cx).is_some() {
            return;
        }
        if self.popup.is_some()
            || self.slash.is_some()
            || self.send_later.as_ref().is_some_and(|s| s.custom.is_none())
        {
            self.step_popup(-1, cx);
            return;
        }
        if !self.text(cx).is_empty() || self.editing.is_some() {
            // Up is the caret key whenever there is nothing to edit.
            self.input.update(cx, |i, cx| i.move_up(cx));
            return;
        }
        let s = self.session.read(cx);
        if !s.capabilities().edit {
            return;
        }
        let me = s.self_user();
        // In a thread the last own reply, otherwise the last own message.
        let found = match &self.reply_root {
            Some(root) => s.last_own_reply(root),
            None => s.window(&self.conversation).and_then(|w| {
                w.messages()
                    .iter()
                    .rev()
                    .find(|m| {
                        m.author.is_some()
                            && m.author.as_ref() == me
                            && m.state == DeliveryState::Delivered
                    })
                    .map(|m| (m.id.clone(), m.text.to_string()))
            }),
        };
        if let Some((id, text)) = found {
            self.begin_edit(id, text, cx);
        }
    }

    fn cancel(&mut self, _: &Cancel, window: &mut Window, cx: &mut Context<Self>) {
        if self.external.is_some() {
            self.finish_external(false, cx);
            return;
        }
        if self.close_link(cx) || self.dismiss_popup(cx) || self.hide_link_card(cx) {
            return;
        }
        // Escape with a code block's language list open closes only the list.
        if self.input.update(cx, |i, cx| i.close_code_menu(cx)) {
            window.focus(&self.input.read(cx).focus_handle(cx), cx);
            return;
        }
        // Escape with the language list open closes only the list.
        if self.snippet_offer.as_ref().is_some_and(|o| o.menu_open) {
            self.toggle_language_menu(window, cx);
            return;
        }
        // Escape on the offer gives the paste back as text: it is never lost.
        if self.snippet_offer.is_some() {
            self.paste_snippet_as_text(cx);
            return;
        }
        if self.editing.is_some() {
            self.cancel_edit(cx);
        } else {
            cx.propagate();
        }
    }
}

/// The last delivered reply of `me` in `thread` (not the root): its id and
/// markup. Sessions answer [`ComposerSource::last_own_reply`] with it.
pub fn last_own_reply(
    thread: &domain::ThreadWindow,
    me: Option<&UserId>,
) -> Option<(MessageId, String)> {
    let me = me?;
    thread
        .replies
        .messages()
        .iter()
        .rev()
        .find(|m| {
            m.author.as_ref() == Some(me)
                && m.state == DeliveryState::Delivered
                && thread.root.as_ref().is_none_or(|r| r.id != m.id)
        })
        .map(|m| (m.id.clone(), m.text.to_string()))
}

/// `t` without leading and trailing whitespace (spans shifted), `None` when nothing is left.
/// The live style a formatting command toggles; lists are text prefixes.
fn style_kind(f: Format) -> Option<StyleKind> {
    match f {
        Format::Bold => Some(StyleKind::Bold),
        Format::Italic => Some(StyleKind::Italic),
        Format::Underline => Some(StyleKind::Underline),
        Format::Strike => Some(StyleKind::Strike),
        Format::Code => Some(StyleKind::Code),
        Format::CodeBlock => Some(StyleKind::CodeBlock),
        Format::Quote => Some(StyleKind::Quote),
        Format::BulletList | Format::NumberedList => None,
    }
}

pub(crate) fn trimmed_body(t: &ComposedText) -> Option<ComposedText> {
    let text: &str = &t.text;
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return None;
    }
    let lead = text.len() - text.trim_start().len();
    let end = lead + trimmed.len();
    let spans = t
        .spans
        .iter()
        .filter(|s| s.range.start >= lead && s.range.end <= end)
        .map(|s| domain::ComposedSpan {
            range: s.range.start - lead..s.range.end - lead,
            inline: s.inline.clone(),
        })
        .collect();
    Some(ComposedText::new(trimmed, spans))
}

impl<S: ComposerSource + 'static> Focusable for Composer<S> {
    /// The input; Join while the user is not in the channel.
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        if self.session.read(cx).must_join(&self.conversation) {
            return self.join_focus.clone();
        }
        self.input.read(cx).focus_handle(cx)
    }
}

impl<S: ComposerSource + 'static> Composer<S> {
    fn render_popup(
        &self,
        p: &Popup,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<S> {
        let people = p.kind == CompletionKind::Person;
        let row_height = if people {
            themes::metrics::SPACE_10
        } else {
            themes::metrics::SPACE_9
        };
        // The highlight slides between the rows, which are of one height.
        let (highlight, sliding) = motion::glide(
            "completion-glide",
            row_height * p.selected as f32,
            window,
            cx,
        );
        let theme = cx.theme().clone();
        let colors = *theme.colors();
        let tokens = themes::parla_tokens(&theme);
        let l = cx.localizer();
        let header = if p.query.is_empty() {
            match p.kind {
                CompletionKind::Person => t!(l, "completion-people").into_owned(),
                CompletionKind::Conversation => t!(l, "completion-channels").into_owned(),
                CompletionKind::Emoji => t!(l, "completion-emoji").into_owned(),
            }
        } else {
            t!(l, "completion-matching", query = p.query.as_str()).into_owned()
        };
        let key = |k: &str, cx: &App| {
            crate::keycap::kbd(SharedString::from(k), colors.border, tokens.text_subtle, cx)
                .bg(colors.surface_background)
        };
        let hint = |cap: gpui::Div, what: String| {
            div()
                .flex()
                .items_center()
                .gap(themes::metrics::SPACE_1)
                .child(cap)
                .child(what)
        };
        let mut rows = div().relative().flex().flex_col().when(sliding, |d| {
            d.child(
                div()
                    .debug_selector(|| "completion-highlight".into())
                    .absolute()
                    .top(highlight)
                    .left_0()
                    .w_full()
                    .h(row_height)
                    .rounded(themes::metrics::radius_xs())
                    .bg(colors.accent_soft),
            )
        });
        let mut list = div()
            .debug_selector(|| "completion-popup".into())
            .flex()
            .flex_col()
            .w(themes::metrics::LAYOUT_POPOVER_LG)
            .p(themes::metrics::SPACE_3)
            .rounded(themes::metrics::radius_lg())
            .border_1()
            .border_color(colors.border)
            .bg(colors.elevated_surface_background)
            .shadow(crate::controls::shadow(crate::controls::Shadow::Lg))
            .child(
                div()
                    .debug_selector(|| "completion-header".into())
                    .px(themes::metrics::SPACE_3)
                    .pt(themes::metrics::SPACE_1)
                    .pb(themes::metrics::SPACE_2)
                    .text_size(themes::metrics::font_size_2xs())
                    .font_weight(themes::metrics::font_weight_semibold())
                    .text_color(tokens.text_subtle)
                    .child(header.to_uppercase()),
            );
        for (i, item) in p.items.iter().enumerate() {
            let selected = i == p.selected;
            let image = item.image.clone().filter(|_| media::has_image_cache(cx));
            let alt = item.label.clone();
            let mut row = div()
                .id(("completion", i))
                .debug_selector(move || format!("completion-row-{i}"))
                .flex()
                .items_center()
                .gap(themes::metrics::SPACE_4)
                .h(row_height)
                .px(themes::metrics::SPACE_5)
                .rounded(metrics::radius_xs())
                .text_size(themes::metrics::font_size_sm())
                .text_color(colors.text)
                .when(selected && !sliding, |d| d.bg(colors.accent_soft));
            if people {
                let (avatar, name, detail) =
                    self.mention_row(item, i, &theme, &colors, &tokens, cx);
                if let Some(avatar) = avatar {
                    row = row.child(avatar);
                }
                // A person's status emoji sits right after the name; a long
                // name cuts with an ellipsis before it.
                let mark = match &item.inline {
                    domain::Inline::User { id, .. } => crate::status_mark::StatusMark::new(
                        self.session
                            .read(cx)
                            .completion_member(id)
                            .and_then(|m| m.status.as_ref()),
                    )
                    .filter(|m| m.visible(crate::now_secs(cx))),
                    _ => None,
                };
                row = row.child(
                    div()
                        .flex()
                        .flex_shrink_0()
                        .max_w_full()
                        .min_w_0()
                        .items_center()
                        .gap(themes::metrics::SPACE_2)
                        .child(
                            div()
                                .min_w_0()
                                .truncate()
                                .font_weight(themes::metrics::font_weight_semibold())
                                .child(name),
                        )
                        .children(mark.map(|mark| {
                            crate::status_mark::status_mark_element(
                                ("completion-status", i),
                                move || format!("completion-status-{i}"),
                                &mark,
                                colors.text,
                            )
                        })),
                );
                if let Some(detail) = detail {
                    row = row.child(
                        div()
                            .min_w_0()
                            .truncate()
                            .text_size(themes::metrics::font_size_xs())
                            .text_color(tokens.text_subtle)
                            .child(detail),
                    );
                }
                if selected {
                    row = row.child(
                        div()
                            .ml_auto()
                            .debug_selector(move || format!("completion-return-{i}"))
                            .child(crate::keycap::kbd(
                                crate::keycap::RETURN.into(),
                                colors.border,
                                tokens.text_subtle,
                                cx,
                            )),
                    );
                }
            } else {
                row = row
                    .when_some(image, |d, image| {
                        d.child(media::emoji_hook(&image, alt.trim_matches(':')))
                    })
                    .child(item.label.clone())
                    .when_some(item.detail.clone(), |d, t| {
                        d.child(div().text_color(colors.text_muted).child(t))
                    })
                    .when_some(item.members_label.clone(), |d, t| {
                        d.child(div().text_color(colors.text_muted).child(t))
                    });
            }
            rows = rows.child(row.on_click(cx.listener(move |this, _, _, cx| {
                if let Some(p) = &mut this.popup {
                    p.selected = i;
                }
                this.accept(cx);
            })));
        }
        list = list.child(rows);
        list.child(
            div()
                .debug_selector(|| "completion-footer".into())
                .flex()
                .flex_wrap()
                .items_center()
                .gap(themes::metrics::SPACE_3)
                .mt(themes::metrics::SPACE_1)
                .px(themes::metrics::SPACE_3)
                .pt(themes::metrics::SPACE_2)
                .border_t_1()
                .border_color(tokens.border_subtle)
                .text_size(themes::metrics::font_size_xs())
                .text_color(tokens.text_subtle)
                .child(hint(
                    key(crate::keycap::UP_DOWN, cx),
                    t!(l, "slash-hint-move").into_owned(),
                ))
                .child(hint(
                    key(crate::keycap::TAB, cx),
                    t!(l, "completion-hint-insert").into_owned(),
                ))
                .child(hint(key("esc", cx), t!(l, "slash-hint-close").into_owned())),
        )
    }

    /// The leading avatar, bold name and subtle detail of an `@` row.
    fn mention_row(
        &self,
        item: &Completion,
        i: usize,
        theme: &themes::Theme,
        colors: &themes::ThemeColors,
        tokens: &themes::ParlaTokens,
        cx: &App,
    ) -> (Option<AnyElement>, SharedString, Option<SharedString>) {
        match &item.inline {
            domain::Inline::User { id, .. } => {
                let s = self.session.read(cx);
                let member = s.completion_member(id);
                let name: SharedString = member
                    .and_then(crate::sidebar::best_name)
                    .map(|n| n.to_string())
                    .unwrap_or_else(|| item.label.trim_start_matches('@').to_string())
                    .into();
                let initials = crate::badge::initials(name.as_ref()).into();
                let avatar = member
                    .and_then(|m| m.avatar_for(themes::metrics::LAYOUT_AVATAR_SM.as_f32()))
                    .cloned();
                let presence = s.completion_presence(id);
                let mut detail = item.detail.as_ref().map(|d| d.to_string()).or_else(|| {
                    member
                        .map(|m| m.handle.as_ref())
                        .filter(|h| !h.is_empty())
                        .map(|h| format!("@{h}"))
                });
                if let Some(title) = member
                    .and_then(|m| m.title.as_ref())
                    .map(|t| t.trim())
                    .filter(|t| !t.is_empty())
                {
                    match &mut detail {
                        Some(d) => {
                            d.push_str(" \u{b7} ");
                            d.push_str(title);
                        }
                        None => detail = Some(title.to_string()),
                    }
                }
                let avatar = crate::message_row::avatar_with_presence(
                    name.as_ref(),
                    initials,
                    theme,
                    themes::metrics::LAYOUT_AVATAR_SM,
                    presence,
                    (("completion-avatar", i), colors.elevated_surface_background),
                    avatar.as_ref(),
                )
                .debug_selector(move || format!("completion-avatar-{i}"))
                .into_any_element();
                (Some(avatar), name, detail.map(Into::into))
            }
            domain::Inline::Group { .. } => (
                Some(
                    div()
                        .debug_selector(move || format!("completion-group-avatar-{i}"))
                        .flex_none()
                        .size(themes::metrics::LAYOUT_AVATAR_SM)
                        .flex()
                        .items_center()
                        .justify_center()
                        .rounded(themes::metrics::radius_sm())
                        .bg(colors.accent_soft)
                        .child(
                            crate::icon::Icon::new(crate::icon::IconName::Users)
                                .size(themes::metrics::ICON_SIZE_SM)
                                .color(tokens.accent_soft_text),
                        )
                        .into_any_element(),
                ),
                item.label.clone(),
                item.members_label.clone().or_else(|| item.detail.clone()),
            ),
            domain::Inline::Broadcast(_) => (
                Some(
                    div()
                        .debug_selector(move || format!("completion-broadcast-avatar-{i}"))
                        .flex_none()
                        .size(themes::metrics::LAYOUT_AVATAR_SM)
                        .flex()
                        .items_center()
                        .justify_center()
                        .rounded(themes::metrics::radius_sm())
                        .bg(colors.accent_soft)
                        .child(
                            crate::icon::Icon::new(crate::icon::IconName::At)
                                .size(themes::metrics::ICON_SIZE_SM)
                                .color(tokens.accent_soft_text),
                        )
                        .into_any_element(),
                ),
                item.label.clone(),
                item.members_label.clone().or_else(|| item.detail.clone()),
            ),
            _ => (None, item.label.clone(), item.detail.clone()),
        }
    }
}

impl<S: ComposerSource + 'static> Composer<S> {
    /// The Send later menu (presets, then Custom...) or its calendar, time and
    /// Schedule button.
    fn render_send_later(&self, cx: &mut Context<Self>) -> Option<gpui::AnyElement> {
        let st = self.send_later.as_ref()?;
        let cfg = self.session.read(cx).send_later(cx);
        let rows = self.send_later_rows_with(&cfg, cx)?;
        let local = self.send_later_local_label_with(&cfg, cx);
        let check = self.custom_check_with(&cfg, cx);
        let theme = cx.theme().clone();
        let colors = theme.colors();
        let tokens = themes::parla_tokens(&theme);
        let zone = cfg.zone.iana_name().unwrap_or("UTC").to_string();
        let l = cx.localizer();
        if let Some(c) = &st.custom {
            // The date lives in a hidden field: the calendar writes it, so
            // Set custom and the keyboard path keep one source of truth.
            let (dp, tp) = (
                t!(l, "send-later-date-placeholder").into_owned(),
                t!(l, "send-later-time-placeholder").into_owned(),
            );
            c.date.update(cx, |i, _| i.set_placeholder(dp));
            c.time.update(cx, |i, _| i.set_placeholder(tp));
            let l = cx.localizer();
            let today = crate::now(cx).to_zoned_datetime(cfg.zone.clone()).date();
            let selected = c.date.read(cx).text().parse::<jiff::civil::Date>().ok();
            let (vy, vm) = c.view;
            let message = match check {
                Some(crate::CustomCheck::Past) => Some(t!(l, "send-later-past").into_owned()),
                Some(crate::CustomCheck::TooFar) => {
                    Some(t!(l, "send-later-too-far", days = domain::MAX_AHEAD_DAYS).into_owned())
                }
                Some(crate::CustomCheck::Invalid) => Some(t!(l, "send-later-invalid").into_owned()),
                _ => None,
            };
            let summary = check.and_then(|c| match c {
                crate::CustomCheck::Ok(at) => {
                    let when = crate::send_later::time_label(at, &cfg, l);
                    Some(
                        t!(
                            l,
                            "send-later-summary",
                            when = when.as_str(),
                            zone = zone.as_str()
                        )
                        .into_owned(),
                    )
                }
                _ => None,
            });
            let month = crate::datetime_picker::month_name(vm, l);
            let heading =
                t!(l, "send-later-month", month = month, year = vy.to_string()).into_owned();
            let mut list = popover_frame(colors)
                .debug_selector(|| "send-later-menu".into())
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .py(themes::metrics::SPACE_3)
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .justify_between()
                                .px(themes::metrics::SPACE_4)
                                .child(crate::controls::on_activate(
                                    div()
                                        .id("send-later-prev-month")
                                        .debug_selector(|| "send-later-prev-month".into())
                                        .flex()
                                        .flex_none()
                                        .items_center()
                                        .justify_center()
                                        .size(themes::metrics::LAYOUT_ICON_BUTTON_SM)
                                        .rounded(themes::metrics::radius_sm())
                                        .cursor_pointer()
                                        .tab_stop(true)
                                        .focusable()
                                        .focus_visible(crate::controls::focus_style(colors))
                                        .tooltip(crate::reactions::tooltip_lazy(|cx| {
                                            t!(cx, "send-later-prev-month").into_owned()
                                        }))
                                        .child(
                                            crate::icon::Icon::new(crate::icon::IconName::ChevLeft)
                                                .size(themes::metrics::ICON_SIZE_BASE)
                                                .color(tokens.text_subtle),
                                        ),
                                    cx,
                                    |this, _, cx| this.shift_calendar(-1, cx),
                                ))
                                .child(
                                    div()
                                        .debug_selector(|| "send-later-month".into())
                                        .flex_1()
                                        .min_w_0()
                                        .truncate()
                                        .text_center()
                                        .text_size(themes::metrics::font_size_sm())
                                        .font_weight(themes::metrics::font_weight_semibold())
                                        .child(heading),
                                )
                                .child(crate::controls::on_activate(
                                    div()
                                        .id("send-later-next-month")
                                        .debug_selector(|| "send-later-next-month".into())
                                        .flex()
                                        .flex_none()
                                        .items_center()
                                        .justify_center()
                                        .size(themes::metrics::LAYOUT_ICON_BUTTON_SM)
                                        .rounded(themes::metrics::radius_sm())
                                        .cursor_pointer()
                                        .tab_stop(true)
                                        .focusable()
                                        .focus_visible(crate::controls::focus_style(colors))
                                        .tooltip(crate::reactions::tooltip_lazy(|cx| {
                                            t!(cx, "send-later-next-month").into_owned()
                                        }))
                                        .child(
                                            crate::icon::Icon::new(
                                                crate::icon::IconName::ChevRight,
                                            )
                                            .size(themes::metrics::ICON_SIZE_BASE)
                                            .color(tokens.text_subtle),
                                        ),
                                    cx,
                                    |this, _, cx| this.shift_calendar(1, cx),
                                )),
                        )
                        .child(crate::datetime_picker::weekday_head(
                            "send-later",
                            &tokens,
                            l,
                        ))
                        .child(crate::datetime_picker::calendar_grid(
                            "send-later",
                            (vy, vm),
                            selected,
                            today,
                            None,
                            colors,
                            &tokens,
                            cx,
                            |this: &mut Self, date, cx| this.pick_day(date, cx),
                        ))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(themes::metrics::SPACE_3)
                                .px(themes::metrics::SPACE_4)
                                .pt(themes::metrics::SPACE_3)
                                .child(
                                    div()
                                        .id("send-later-time")
                                        .debug_selector(|| "send-later-time".into())
                                        .flex()
                                        .flex_1()
                                        .min_w_0()
                                        .items_center()
                                        .gap(themes::metrics::SPACE_2)
                                        .h(themes::metrics::ruled_rows(
                                            themes::metrics::LAYOUT_INPUT_MIN,
                                            &[themes::metrics::font_size_md()],
                                            2,
                                        ))
                                        .px(themes::metrics::SPACE_4)
                                        .rounded(themes::metrics::radius_md())
                                        .border_1()
                                        .border_color(tokens.border_control)
                                        .bg(colors.surface_background)
                                        .child(
                                            crate::icon::Icon::new(crate::icon::IconName::Clock)
                                                .size(themes::metrics::ICON_SIZE_SM)
                                                .color(tokens.text_subtle),
                                        )
                                        .child(div().flex_1().min_w_0().child(c.time.clone())),
                                )
                                .child(crate::controls::on_activate(
                                    crate::controls::button(
                                        "send-later-schedule",
                                        t!(cx, "send-later-schedule").into_owned(),
                                        crate::controls::ButtonKind::Primary,
                                        matches!(check, Some(crate::CustomCheck::Ok(_))),
                                        colors,
                                    )
                                    .debug_selector(|| "send-later-schedule".into())
                                    .flex_none()
                                    .min_h(themes::metrics::LAYOUT_INPUT_MIN)
                                    .px(themes::metrics::SPACE_5)
                                    .text_size(themes::metrics::font_size_sm()),
                                    cx,
                                    |this, _, cx| this.submit_custom(cx),
                                )),
                        )
                        .when_some(summary, |d, line| {
                            d.child(
                                div()
                                    .debug_selector(|| "send-later-summary".into())
                                    .px(themes::metrics::SPACE_4)
                                    .pt(themes::metrics::SPACE_2)
                                    .text_size(themes::metrics::font_size_2xs())
                                    .text_color(tokens.text_subtle)
                                    .child(line),
                            )
                        })
                        .when_some(message, |d, m| {
                            d.child(
                                div()
                                    .debug_selector(|| "send-later-error".into())
                                    .px(themes::metrics::SPACE_4)
                                    .pt(themes::metrics::SPACE_2)
                                    .text_color(theme.status().error)
                                    .text_size(themes::metrics::font_size_2xs())
                                    .child(m),
                            )
                        }),
                );
            if let Some(label) = local {
                list = list.child(
                    div()
                        .px(themes::metrics::SPACE_4)
                        .pt(themes::metrics::SPACE_2)
                        .text_size(themes::metrics::font_size_2xs())
                        .text_color(tokens.text_subtle)
                        .child(label),
                );
            }
            return Some(list.into_any_element());
        }
        let mut list = popover_frame(colors)
            .debug_selector(|| "send-later-menu".into())
            .child(
                div()
                    .debug_selector(|| "send-later-heading".into())
                    .px(themes::metrics::SPACE_5)
                    .pb(themes::metrics::SPACE_2)
                    .text_size(themes::metrics::font_size_2xs())
                    .font_weight(themes::metrics::font_weight_semibold())
                    .text_color(tokens.text_subtle)
                    .child(t!(l, "send-later-title").into_owned().to_uppercase()),
            )
            .when_some(local, |d, label| {
                d.child(
                    div()
                        .px(themes::metrics::SPACE_5)
                        .pb(themes::metrics::SPACE_2)
                        .text_size(themes::metrics::font_size_2xs())
                        .text_color(tokens.text_subtle)
                        .child(label),
                )
            });
        for (i, r) in rows.into_iter().enumerate() {
            let disabled = r.disabled.clone();
            list = list.child(
                div()
                    .id(("send-later", i))
                    .flex()
                    .items_center()
                    .gap(themes::metrics::SPACE_3)
                    .mx(themes::metrics::SPACE_2)
                    .px(themes::metrics::SPACE_4)
                    .h(themes::metrics::SPACE_9)
                    .rounded(themes::metrics::radius_sm())
                    .text_size(themes::metrics::font_size_sm())
                    .text_color(if disabled.is_some() {
                        colors.text_muted
                    } else {
                        colors.text
                    })
                    .when(i == st.selected, |d| d.bg(colors.accent_soft))
                    .child(
                        crate::icon::Icon::new(r.icon)
                            .size(themes::metrics::ICON_SIZE_MD)
                            .color(tokens.text_subtle),
                    )
                    .child(div().flex_1().min_w_0().truncate().child(r.label))
                    .when_some(r.detail, |d, date| {
                        d.child(
                            div()
                                .flex_none()
                                .text_size(themes::metrics::font_size_xs())
                                .text_color(tokens.text_subtle)
                                .child(date),
                        )
                    })
                    .when_some(disabled, |d, why| {
                        d.child(
                            div()
                                .text_size(themes::metrics::font_size_2xs())
                                .text_color(colors.text_muted)
                                .child(why),
                        )
                    })
                    .on_click(cx.listener(move |this, _, w, cx| {
                        if let Some(s) = &mut this.send_later {
                            s.selected = i;
                        }
                        this.choose_send_later(i, w, cx);
                    })),
            );
        }
        Some(list.into_any_element())
    }

    fn render_slash_menu(
        &self,
        m: &SlashState,
        max_height: Pixels,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<S> {
        let row_height = themes::metrics::LAYOUT_SLASH_ROW;
        let (highlight, sliding) =
            motion::glide("slash-glide", row_height * m.selected as f32, window, cx);
        let theme = cx.theme().clone();
        let colors = theme.colors();
        let tokens = themes::parla_tokens(&theme);
        let typed = slash_menu::query(self.input.read(cx).text()).unwrap_or("");
        let header = if typed.is_empty() {
            t!(cx, "slash-header-all").into_owned()
        } else {
            t!(cx, "slash-header-matching", query = typed).into_owned()
        };
        let key = |sel: &'static str, k: &str, what: String| {
            div()
                .debug_selector(move || sel.into())
                .flex()
                .items_center()
                .gap(metrics::SPACE_2)
                .child(
                    crate::keycap::kbd(
                        SharedString::from(k),
                        colors.border,
                        tokens.text_subtle,
                        cx,
                    )
                    .bg(colors.surface_background),
                )
                .child(what)
        };
        let list = div()
            .debug_selector(|| "slash-menu".into())
            .flex()
            .flex_col()
            .w_full()
            .max_h(max_height)
            .p(metrics::SPACE_3)
            .rounded(themes::metrics::radius_lg())
            .border_1()
            .border_color(colors.border)
            .bg(colors.elevated_surface_background)
            .shadow(crate::controls::shadow(crate::controls::Shadow::Lg))
            .child(
                div()
                    .debug_selector(|| "slash-header".into())
                    .flex_none()
                    .px(metrics::SPACE_5)
                    .pt(metrics::SPACE_2)
                    .pb(metrics::SPACE_2)
                    .text_size(themes::metrics::font_size_2xs())
                    .font_weight(themes::metrics::font_weight_semibold())
                    .text_color(tokens.text_subtle)
                    .child(header.to_uppercase()),
            );
        // The rows scroll between the header and the footer.
        let mut rows = div()
            .id("slash-list")
            .debug_selector(|| "slash-list".into())
            .flex()
            .flex_col()
            .min_h_0()
            .overflow_y_scroll()
            .track_scroll(&self.slash_scroll)
            .relative()
            // Always the first child (rows are items 1..), drawn while the
            // highlight slides.
            .child(
                div()
                    .absolute()
                    .top_0()
                    .left_0()
                    .w_full()
                    .when(sliding, |d| {
                        d.debug_selector(|| "slash-highlight".into())
                            .top(highlight)
                            .h(row_height)
                            .rounded(themes::metrics::radius_chrome())
                            .bg(colors.accent_soft)
                    }),
            );
        for (i, e) in m.items.iter().enumerate() {
            let selected = i == m.selected;
            rows = rows.child(
                div()
                    .id(("slash", i))
                    .debug_selector(move || format!("slash-row-{i}"))
                    .flex()
                    .items_center()
                    .gap(metrics::SPACE_5)
                    .flex_none()
                    .h(themes::metrics::LAYOUT_SLASH_ROW)
                    .px(metrics::SPACE_5)
                    .rounded(themes::metrics::radius_chrome())
                    .text_size(themes::metrics::font_size_sm())
                    .text_color(colors.text)
                    .when(selected && !sliding, |d| d.bg(colors.accent_soft))
                    .child(
                        div()
                            .debug_selector(move || format!("slash-name-{i}"))
                            .flex_none()
                            .min_w(themes::metrics::LAYOUT_COMMAND_NAME)
                            .font_family(self.code_font.clone())
                            .font_weight(themes::metrics::font_weight_medium())
                            .text_color(colors.text)
                            .child(format!("/{}", e.name)),
                    )
                    .when_some(e.hint.clone(), |d, hint| {
                        d.child(
                            div()
                                .debug_selector(move || format!("slash-hint-{i}"))
                                .min_w_0()
                                .truncate()
                                .font_family(self.code_font.clone())
                                .text_color(tokens.text_subtle)
                                .child(hint),
                        )
                    })
                    .child(
                        div()
                            .id(("slash-desc", i))
                            .debug_selector(move || format!("slash-desc-{i}"))
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_color(colors.text_muted)
                            .child(match &e.description {
                                Some(d) => d.to_string(),
                                None => slash_menu::description(cx.localizer(), &e.name),
                            }),
                    )
                    .child({
                        // A plugin's command is told apart on the signal soft
                        // ground with no frame (board `.src.plug`).
                        let plugin = matches!(e.source, slash_menu::SlashSource::Plugin(_));
                        div()
                            .debug_selector(move || format!("slash-source-{i}"))
                            .flex_none()
                            .px(metrics::SPACE_4)
                            .py(metrics::SPACE_1)
                            .rounded(metrics::radius_full())
                            .text_size(themes::metrics::font_size_2xs())
                            .font_weight(themes::metrics::font_weight_semibold())
                            .map(|d| {
                                if plugin {
                                    d.bg(tokens.signal_soft).text_color(tokens.signal_text)
                                } else {
                                    d.border_1()
                                        .border_color(colors.border)
                                        .bg(tokens.bg_sunken)
                                        .text_color(colors.text_muted)
                                }
                            })
                            .child(e.source.label(cx.localizer()))
                    })
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if let Some(m) = &mut this.slash {
                            m.selected = i;
                        }
                        this.accept_slash(cx);
                    })),
            );
        }
        list.child(rows).child(
            div()
                .debug_selector(|| "slash-footer".into())
                .flex_none()
                .flex()
                .flex_wrap()
                .gap(metrics::SPACE_5)
                .mt(metrics::SPACE_2)
                .px(metrics::SPACE_5)
                .pt(metrics::SPACE_4)
                .pb(metrics::SPACE_2)
                .border_t_1()
                .border_color(tokens.border_subtle)
                .text_size(themes::metrics::font_size_xs())
                .text_color(tokens.text_subtle)
                .child(key(
                    "slash-hint-move",
                    crate::keycap::UP_DOWN,
                    t!(cx, "slash-hint-move").into_owned(),
                ))
                .child(key(
                    "slash-hint-complete",
                    crate::keycap::TAB,
                    t!(cx, "slash-hint-complete").into_owned(),
                ))
                .child(key(
                    "slash-hint-run",
                    crate::keycap::RETURN,
                    t!(cx, "slash-hint-run").into_owned(),
                ))
                .child(key(
                    "slash-hint-close",
                    "esc",
                    t!(cx, "slash-hint-close").into_owned(),
                )),
        )
    }

    /// The composer of an expired session: a dashed, read-only strip.
    fn render_read_only(&self, cx: &mut Context<Self>) -> impl IntoElement + use<S> {
        let colors = *cx.theme().colors();
        let tokens = themes::parla_tokens(cx.theme());
        div()
            .debug_selector(|| "composer-read-only".into())
            .w_full()
            .px(metrics::SPACE_5)
            .py(metrics::SPACE_4)
            .bg(self.ground(&colors))
            .child(
                div()
                    .id("composer-read-only")
                    .w_full()
                    .h(themes::metrics::LAYOUT_COMPOSER_READ_ONLY)
                    .flex()
                    .items_center()
                    .justify_center()
                    .gap(themes::metrics::SPACE_2)
                    .rounded(themes::metrics::radius_lg())
                    .border_1()
                    .border_dashed()
                    .border_color(colors.border_strong)
                    .text_size(themes::metrics::font_size_sm())
                    .text_color(tokens.text_subtle)
                    .child(
                        crate::icon::Icon::new(crate::icon::IconName::Lock)
                            .size(themes::metrics::ICON_SIZE_SM)
                            .color(tokens.text_subtle),
                    )
                    .child(t!(cx, "composer-read-only").into_owned()),
            )
    }

    /// The composer of a channel the user is not in: a line saying so and
    /// Join, which sending needs first. The draft waits in the input.
    fn render_join(&self, cx: &mut Context<Self>) -> impl IntoElement + use<S> {
        let colors = *cx.theme().colors();
        let tokens = themes::parla_tokens(cx.theme());
        let joining = self.session.read(cx).joining(&self.conversation);
        let label = if joining {
            self.join_text.joining.clone()
        } else {
            self.join_text.join.clone()
        };
        let button = crate::controls::button(
            "composer-join-button",
            label,
            crate::controls::ButtonKind::Primary,
            !joining,
            &colors,
        )
        .track_focus(&self.join_focus)
        .debug_selector(|| "composer-join-button".into());
        let join = crate::controls::on_activate(button, cx, |this: &mut Self, _, cx| {
            let s = this.session.read(cx);
            if s.joining(&this.conversation) || !s.must_join(&this.conversation) {
                return;
            }
            let c = this.conversation.clone();
            this.session.update(cx, |s, cx| s.join_conversation(c, cx));
        });
        div()
            .debug_selector(|| "composer-join".into())
            .w_full()
            .px(metrics::SPACE_5)
            .py(metrics::SPACE_4)
            .bg(self.ground(&colors))
            .child(
                div()
                    .id("composer-join")
                    .w_full()
                    .min_h(themes::metrics::LAYOUT_COMPOSER_MIN)
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .justify_center()
                    .gap(themes::metrics::SPACE_5)
                    .px(themes::metrics::SPACE_5)
                    .rounded(themes::metrics::radius_lg())
                    .border_1()
                    .border_color(colors.border)
                    .child(
                        div()
                            .text_size(themes::metrics::font_size_sm())
                            .text_color(tokens.text_subtle)
                            .child(self.join_text.prompt.clone()),
                    )
                    .child(join),
            )
    }

    /// The panel shown for a long paste: title, language and the choice between a snippet
    /// and plain text.
    fn render_snippet_offer(
        &self,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<gpui::AnyElement> {
        let o = self.snippet_offer.as_ref()?;
        let theme = cx.theme();
        let colors = *theme.colors();
        let tokens = themes::parla_tokens(theme);
        let l = i18n::gpui::localizer(cx);
        o.title.update(cx, |i, _| {
            // The empty title is a real choice: the file is `snippet.<ext>`.
            i.set_placeholder(crate::snippet::file_name("", o.language))
        });
        let filter_hint = t!(l, "snippet-offer-filter").into_owned();
        o.filter.update(cx, |i, _| i.set_placeholder(filter_hint));
        let title_focused = o.title.read(cx).focus_handle(cx).is_focused(window);
        let label = |text: String| {
            div()
                .text_size(metrics::font_size_2xs())
                .font_weight(metrics::font_weight_semibold())
                .text_color(colors.text_muted)
                .child(text)
        };
        let lang_button = crate::controls::on_activate(
            div()
                .id("composer-snippet-language")
                .debug_selector(|| "composer-snippet-language".into())
                .flex()
                .items_center()
                .gap(metrics::SPACE_4)
                .h(metrics::LAYOUT_INPUT_MIN)
                .px(metrics::SPACE_5)
                .rounded(metrics::radius_md())
                .border_1()
                .border_color(tokens.border_control)
                .bg(colors.surface_background)
                .cursor_pointer()
                .tab_stop(true)
                .focusable()
                .focus_visible(crate::controls::focus_style(&colors))
                .when(o.menu_open, |d| {
                    d.border_color(colors.border_focused)
                        .shadow(crate::controls::ring(&colors))
                })
                .child(
                    div()
                        .px(metrics::SPACE_3)
                        .rounded(metrics::radius_sm())
                        .bg(colors.accent_soft)
                        .text_color(tokens.accent_soft_text)
                        .text_size(metrics::font_size_2xs())
                        .font_weight(metrics::font_weight_semibold())
                        .child(o.language.display(&l)),
                )
                .when(o.auto, |d| {
                    d.child(
                        div()
                            .text_size(metrics::font_size_2xs())
                            .text_color(tokens.text_subtle)
                            .child(t!(l, "snippet-offer-auto").into_owned()),
                    )
                })
                .child(div().flex_1())
                .child(
                    crate::icon::Icon::new(if o.menu_open {
                        crate::icon::IconName::ChevUp
                    } else {
                        crate::icon::IconName::ChevDown
                    })
                    .size(metrics::ICON_SIZE_SM)
                    .color(tokens.text_subtle),
                ),
            cx,
            |this, window, cx| this.toggle_language_menu(window, cx),
        );
        // The language list: a popover under the button with a filter and the matches.
        let menu = o.menu_open.then(|| {
            let matches = Self::offer_languages(o, cx);
            let selected = o.selected.min(matches.len().saturating_sub(1));
            let filter_row = div()
                .debug_selector(|| "composer-snippet-filter".into())
                .flex()
                .items_center()
                .gap(metrics::SPACE_4)
                .h(metrics::text_rows(
                    metrics::LAYOUT_MENU_ROW,
                    &[metrics::font_size_xs()],
                ))
                .px(metrics::SPACE_4)
                .rounded(metrics::radius_md())
                .bg(tokens.bg_sunken)
                .text_size(metrics::font_size_xs())
                .child(
                    crate::icon::Icon::new(crate::icon::IconName::Search)
                        .size(metrics::ICON_SIZE_SM)
                        .color(tokens.text_subtle),
                )
                .child(div().flex_1().min_w_0().child(o.filter.clone()));
            let rows = matches.iter().enumerate().map(|(ix, lang)| {
                let current = lang.id == o.language.id;
                let on = ix == selected;
                let (hover, id) = (colors.element_hover, lang.id);
                crate::controls::on_activate(
                    div()
                        .id(("composer-snippet-lang", ix))
                        .debug_selector(move || format!("composer-snippet-lang-{id}"))
                        .flex()
                        .items_center()
                        .gap(metrics::SPACE_4)
                        .px(metrics::SPACE_4)
                        .h(metrics::text_rows(
                            metrics::LAYOUT_MENU_ROW,
                            &[metrics::font_size_xs()],
                        ))
                        .rounded(metrics::radius_md())
                        .text_size(metrics::font_size_xs())
                        .text_color(if on {
                            tokens.accent_soft_text
                        } else {
                            colors.text
                        })
                        .when(on, |d| d.bg(colors.accent_soft))
                        .when(current, |d| d.font_weight(metrics::font_weight_semibold()))
                        .cursor_pointer()
                        .hover(move |d| d.bg(hover))
                        .child(div().flex_1().child(lang.display(&l)))
                        .when(current, |d| {
                            d.child(
                                crate::icon::Icon::new(crate::icon::IconName::Check)
                                    .size(metrics::ICON_SIZE_SM)
                                    .color(tokens.accent_soft_text),
                            )
                        }),
                    cx,
                    move |this, window, cx| {
                        this.set_snippet_language(id, cx);
                        if let Some(o) = &this.snippet_offer {
                            window.focus(&o.title.read(cx).focus_handle(cx), cx);
                        }
                    },
                )
            });
            div()
                .id("composer-snippet-languages")
                .debug_selector(|| "composer-snippet-languages".into())
                .absolute()
                .top_full()
                .left_0()
                .right_0()
                .mt(metrics::SPACE_2)
                // A bounded, scrolling list: the full list is taller than
                // the dialog.
                .max_h(metrics::LAYOUT_POPOVER_SM)
                .overflow_y_scroll()
                .occlude()
                .flex()
                .flex_col()
                .gap(metrics::SPACE_1)
                .p(metrics::SPACE_3)
                .rounded(metrics::radius_lg())
                .border_1()
                .border_color(colors.border)
                .bg(colors.elevated_surface_background)
                .shadow(crate::controls::shadow(crate::controls::Shadow::Md))
                .child(filter_row)
                .children(rows)
                .when(matches.is_empty(), |d| {
                    d.child(
                        div()
                            .px(metrics::SPACE_4)
                            .h(metrics::text_rows(
                                metrics::LAYOUT_MENU_ROW,
                                &[metrics::font_size_xs()],
                            ))
                            .flex()
                            .items_center()
                            .text_size(metrics::font_size_xs())
                            .text_color(tokens.text_subtle)
                            .child(t!(l, "snippet-offer-no-language").into_owned()),
                    )
                })
        });
        let preview = crate::snippet::render_preview(
            &o.text,
            o.language,
            cx.theme(),
            self.code_font.clone(),
            o.numbers,
            o.wrap,
        )
        .debug_selector(|| "composer-snippet-preview".into());
        // The options under the preview: two switches and the file checkbox.
        let switch_row = |id: &'static str, label: String, on: bool, option: SnippetOption| {
            crate::controls::on_activate(
                div()
                    .id(id)
                    .debug_selector(move || id.to_string())
                    .flex()
                    .items_center()
                    .gap(metrics::SPACE_3)
                    .cursor_pointer()
                    .tab_stop(true)
                    .focusable()
                    .focus_visible(crate::controls::focus_style(&colors))
                    .role(gpui::Role::Switch)
                    .aria_label(label.clone())
                    .aria_toggled(if on {
                        gpui::Toggled::True
                    } else {
                        gpui::Toggled::False
                    })
                    .text_size(metrics::font_size_xs())
                    .text_color(colors.text_muted)
                    .child(crate::settings_controls::switch(
                        format!("{id}-switch"),
                        on,
                        &colors,
                        tokens.switch_thumb,
                    ))
                    .child(label),
                cx,
                move |this, _, cx| this.toggle_snippet_option(option, cx),
            )
        };
        let options = div()
            .flex()
            .items_center()
            .gap(metrics::SPACE_6)
            .child(switch_row(
                "composer-snippet-wrap",
                t!(l, "snippet-offer-wrap").into_owned(),
                o.wrap,
                SnippetOption::Wrap,
            ))
            .child(switch_row(
                "composer-snippet-numbers",
                t!(l, "snippet-offer-numbers").into_owned(),
                o.numbers,
                SnippetOption::Numbers,
            ))
            .child(div().flex_1())
            .child(crate::controls::on_activate(
                div()
                    .id("composer-snippet-as-file")
                    .debug_selector(|| "composer-snippet-as-file".into())
                    .flex()
                    .items_center()
                    .gap(metrics::SPACE_3)
                    .cursor_pointer()
                    .tab_stop(true)
                    .focusable()
                    .focus_visible(crate::controls::focus_style(&colors))
                    .role(gpui::Role::CheckBox)
                    .aria_toggled(if o.as_file {
                        gpui::Toggled::True
                    } else {
                        gpui::Toggled::False
                    })
                    .text_size(metrics::font_size_xs())
                    .text_color(colors.text_muted)
                    .child(crate::controls::check_box_small(
                        "check",
                        o.as_file,
                        &colors,
                        tokens.border_control,
                    ))
                    .child(t!(l, "snippet-offer-as-file").into_owned()),
                cx,
                |this, _, cx| this.toggle_snippet_option(SnippetOption::AsFile, cx),
            ));
        let card = div()
            .id("composer-snippet-offer")
            .track_focus(&o.focus)
            .debug_selector(|| "composer-snippet-offer".into())
            .role(gpui::Role::Dialog)
            .occlude()
            .flex()
            .flex_col()
            .gap(metrics::SPACE_5)
            .w_full()
            .max_w(metrics::LAYOUT_CODE_MAX_W)
            .p(metrics::SPACE_7)
            .rounded(metrics::radius_tile())
            .border_1()
            .border_color(colors.border)
            .bg(colors.elevated_surface_background)
            .shadow(crate::controls::shadow(crate::controls::Shadow::Lg))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(metrics::SPACE_4)
                    .child(
                        crate::icon::Icon::new(crate::icon::IconName::Code)
                            .size(metrics::ICON_SIZE_SM)
                            .color(colors.text_muted),
                    )
                    .child(
                        div()
                            .flex_1()
                            .text_size(metrics::font_size_xl())
                            .font_weight(metrics::font_weight_bold())
                            .text_color(colors.text)
                            .child(t!(l, "snippet-offer-dialog-title").into_owned()),
                    )
                    .child(
                        div()
                            .text_size(metrics::font_size_xs())
                            .text_color(tokens.text_subtle)
                            .child(
                                t!(l, "snippet-offer-heading", count = o.lines as i64).into_owned(),
                            ),
                    )
                    .child(
                        crate::controls::icon_button(
                            "composer-snippet-dismiss",
                            crate::icon::IconName::X,
                            t!(l, "snippet-offer-dismiss").into_owned(),
                            &colors,
                            {
                                let this = cx.entity();
                                move |_, cx| this.update(cx, |c, cx| c.dismiss_snippet_offer(cx))
                            },
                        )
                        .debug_selector(|| "composer-snippet-dismiss".into()),
                    ),
            )
            .child(
                div()
                    .flex()
                    .gap(metrics::SPACE_5)
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(metrics::SPACE_2)
                            .flex_1()
                            .child(label(t!(l, "snippet-offer-title").into_owned()))
                            .child(
                                div()
                                    .debug_selector(|| "composer-snippet-title".into())
                                    .h(metrics::ruled_rows(
                                        metrics::LAYOUT_INPUT_MIN,
                                        &[metrics::font_size_md()],
                                        2,
                                    ))
                                    .px(metrics::SPACE_5)
                                    .flex()
                                    .items_center()
                                    .rounded(metrics::radius_md())
                                    .border_1()
                                    .border_color(tokens.border_control)
                                    // The focus ring, as on every field.
                                    .when(title_focused, |d| {
                                        d.border_color(colors.border_focused)
                                            .shadow(crate::controls::ring(&colors))
                                    })
                                    .child(o.title.clone()),
                            ),
                    )
                    .child(
                        div()
                            .relative()
                            .flex()
                            .flex_col()
                            .gap(metrics::SPACE_2)
                            .flex_1()
                            .child(label(t!(l, "snippet-offer-language").into_owned()))
                            .child(lang_button)
                            // Painted last, so the preview and the buttons
                            // below never cover the list.
                            .children(menu.map(|m| gpui::deferred(m).priority(2))),
                    ),
            )
            .child(preview)
            .child(options)
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_end()
                    .gap(metrics::SPACE_4)
                    .child(crate::controls::on_activate(
                        crate::controls::button(
                            "composer-snippet-paste",
                            t!(l, "snippet-offer-paste").into_owned(),
                            crate::controls::ButtonKind::Secondary,
                            true,
                            &colors,
                        )
                        .debug_selector(|| "composer-snippet-paste".into()),
                        cx,
                        |this, _, cx| this.paste_snippet_as_text(cx),
                    ))
                    .child(crate::controls::on_activate(
                        crate::controls::button(
                            "composer-snippet-code",
                            t!(l, "snippet-offer-code").into_owned(),
                            crate::controls::ButtonKind::Secondary,
                            true,
                            &colors,
                        )
                        // Enter is this button's, not the dialog's "create snippet".
                        .key_context(BUTTON_CONTEXT)
                        .debug_selector(|| "composer-snippet-code".into()),
                        cx,
                        |this, _, cx| this.paste_snippet_as_code_block(cx),
                    ))
                    .child(crate::controls::on_activate(
                        crate::controls::button(
                            "composer-snippet-share",
                            t!(l, "snippet-offer-share").into_owned(),
                            crate::controls::ButtonKind::Primary,
                            true,
                            &colors,
                        )
                        .debug_selector(|| "composer-snippet-share".into()),
                        cx,
                        |this, _, cx| this.create_snippet(cx),
                    )),
            );
        // A dialog over a scrim on the whole window (board: a 760px popover).
        let viewport = window.viewport_size();
        Some(
            gpui::deferred(
                gpui::anchored()
                    .position(gpui::point(gpui::px(0.0), gpui::px(0.0)))
                    .child(
                        div()
                            .id("composer-snippet-scrim")
                            .w(viewport.width)
                            .h(viewport.height)
                            .flex()
                            .justify_center()
                            .items_start()
                            .px(metrics::SPACE_6)
                            .pt(metrics::LAYOUT_DIALOG_TOP)
                            .bg(tokens.bg_overlay)
                            .occlude()
                            .child(card),
                    ),
            )
            .priority(1)
            .into_any_element(),
        )
    }

    /// One chip per staged file: type badge or thumbnail, name, status, and its actions.
    fn render_staged(
        &self,
        files: &[StagedFile],
        cx: &mut Context<Self>,
    ) -> Option<gpui::AnyElement> {
        if files.is_empty() {
            return None;
        }
        let theme = cx.theme();
        let colors = *theme.colors();
        let error = theme.status().error;
        let ok = theme.status().success;
        let tokens = themes::parla_tokens(theme);
        let l = i18n::gpui::localizer(cx);
        let chips = files.iter().map(|f| {
            let id = f.id;
            let failed = matches!(f.state, StagedState::Failed(_) | StagedState::Cancelled);
            let size = crate::files::format_size(f.size, &l);
            let name = f.name.to_string();
            let ext = std::path::Path::new(&name)
                .extension()
                .map(|e| e.to_string_lossy().to_uppercase())
                .filter(|e| e.chars().count() <= 4);
            // Images take the signal tint, every other kind the accent tint; a failed chip
            // sits on the surface in the danger colour.
            let is_image = ext.as_deref().is_some_and(|e| {
                matches!(
                    e,
                    "PNG" | "JPG" | "JPEG" | "GIF" | "WEBP" | "SVG" | "BMP" | "HEIC"
                )
            });
            let (badge_bg, badge_fg) = if failed {
                (colors.surface_background, error)
            } else if is_image {
                (tokens.signal_soft, tokens.signal_text)
            } else {
                (colors.accent_soft, tokens.accent_soft_text)
            };
            let ext = match &f.snippet {
                // A snippet's badge says what it is, whatever the file name ends in.
                Some(_) => Some("</>".to_string()),
                None => ext,
            };
            let lead = match &f.thumb {
                Some(path) => gpui::img(path.clone())
                    .w(metrics::LAYOUT_FILE_BADGE_WIDTH)
                    .h(metrics::LAYOUT_FILE_BADGE_HEIGHT)
                    .flex_none()
                    .rounded(metrics::radius_sm())
                    .object_fit(gpui::ObjectFit::Cover)
                    .into_any_element(),
                None => div()
                    .debug_selector(move || format!("composer-staged-badge-{id}"))
                    .flex()
                    .flex_none()
                    .items_center()
                    .justify_center()
                    .w(metrics::LAYOUT_FILE_BADGE_WIDTH)
                    .h(metrics::LAYOUT_FILE_BADGE_HEIGHT)
                    .rounded(metrics::radius_sm())
                    .bg(badge_bg)
                    .text_color(badge_fg)
                    .text_size(metrics::font_size_3xs())
                    .font_weight(metrics::font_weight_bold())
                    .child(match ext {
                        Some(e) => div().child(e).into_any_element(),
                        None => crate::icon::Icon::new(crate::icon::IconName::File)
                            .size(metrics::ICON_SIZE_SM)
                            .color(badge_fg)
                            .into_any_element(),
                    })
                    .into_any_element(),
            };
            let (status, status_color) = match &f.state {
                StagedState::Ready if f.snippet.is_some() => {
                    let s = f.snippet.as_ref().expect("checked");
                    (
                        t!(
                            l,
                            "composer-staged-snippet",
                            // The id names the language in the UI language ("Plain text" translated).
                            language = crate::snippet::language_by_id(&s.language)
                                .map_or_else(|| s.language.to_string(), |lang| lang.display(&l)),
                            lines = t!(l, "snippet-lines", count = s.lines as i64).into_owned()
                        )
                        .into_owned(),
                        ok,
                    )
                }
                StagedState::Ready => (
                    t!(l, "composer-staged-ready", size = size.as_str()).into_owned(),
                    ok,
                ),
                StagedState::Uploading(None) => (
                    t!(l, "composer-staged-uploading", size = size.as_str()).into_owned(),
                    tokens.text_subtle,
                ),
                StagedState::Uploading(Some(p)) => (
                    crate::files::upload_progress(f.size, *p, &l),
                    tokens.text_subtle,
                ),
                StagedState::Failed(why) => (
                    t!(l, "composer-staged-failed", reason = why.as_ref()).into_owned(),
                    error,
                ),
                StagedState::Cancelled => (t!(l, "composer-staged-cancelled").into_owned(), error),
            };
            let bar = match f.state {
                StagedState::Uploading(Some(p)) => Some(p.clamp(0.0, 1.0)),
                _ => None,
            };
            let uploading = matches!(f.state, StagedState::Uploading(_));
            let this = cx.entity();
            let remove = {
                let this = this.clone();
                let label = if uploading {
                    t!(l, "composer-staged-cancel", name = name.as_str()).into_owned()
                } else {
                    t!(l, "composer-staged-remove", name = name.as_str()).into_owned()
                };
                crate::controls::icon_button_sized(
                    ("composer-staged-remove", id),
                    crate::icon::IconName::X,
                    label,
                    crate::controls::IconButtonSize::Small,
                    &colors,
                    move |_, cx| {
                        this.update(cx, |c, cx| {
                            if uploading {
                                c.cancel_staged(id, cx)
                            } else {
                                c.remove_staged(id, cx)
                            }
                        })
                    },
                )
                .debug_selector(move || format!("composer-staged-remove-{id}"))
                .key_context(BUTTON_CONTEXT)
            };
            let status_line = div()
                .flex()
                .items_center()
                .gap(metrics::SPACE_2)
                .text_size(metrics::font_size_xs())
                .text_color(status_color)
                .when(matches!(f.state, StagedState::Ready), |d| {
                    d.font_weight(metrics::font_weight_semibold()).child(
                        crate::icon::Icon::new(crate::icon::IconName::CheckCircle)
                            .size(metrics::ICON_SIZE_SM)
                            .color(status_color),
                    )
                })
                .child(div().min_w_0().truncate().child(status.clone()));
            div()
                .id(("composer-staged", id))
                .debug_selector(move || format!("composer-staged-{id}"))
                .flex()
                .flex_none()
                .items_center()
                .gap(metrics::SPACE_4)
                .map(|d| {
                    if failed {
                        // Wide enough for the error on one line; the tooltip has
                        // the rest of a longer one.
                        d.min_w(metrics::LAYOUT_UPLOAD_CHIP)
                            .max_w(metrics::LAYOUT_POPOVER_LG)
                            .tooltip(crate::reactions::tooltip_view(status.clone()))
                    } else {
                        d.w(metrics::LAYOUT_UPLOAD_CHIP)
                    }
                })
                .p(metrics::SPACE_4)
                .rounded(metrics::radius_control_lg())
                .border_1()
                .border_color(if failed { error } else { colors.border })
                .bg(if failed {
                    tokens.danger_soft
                } else {
                    colors.surface_background
                })
                .child(lead)
                .child(
                    div()
                        .flex()
                        .flex_col()
                        // A failed chip is sized by its text.
                        .map(|d| if failed { d.flex_auto() } else { d.flex_1() })
                        .min_w_0()
                        .gap(metrics::SPACE_1)
                        .child(
                            div()
                                .truncate()
                                .text_size(metrics::font_size_xs())
                                .font_weight(metrics::font_weight_semibold())
                                .text_color(colors.text)
                                .child(name.clone()),
                        )
                        .child(status_line)
                        .when_some(bar, |d, p| {
                            d.child(
                                div()
                                    .id(("composer-staged-bar", id))
                                    .role(gpui::Role::ProgressIndicator)
                                    .aria_label(
                                        t!(l, "composer-staged-bar", name = name.as_str())
                                            .into_owned(),
                                    )
                                    .aria_min_numeric_value(0.0)
                                    .aria_max_numeric_value(100.0)
                                    .aria_numeric_value((p * 100.0).round() as f64)
                                    .w_full()
                                    .h(metrics::SPACE_2)
                                    .rounded(metrics::radius_xs())
                                    .bg(tokens.bg_sunken)
                                    .child(
                                        div()
                                            .h_full()
                                            .w(gpui::relative(p))
                                            .rounded(metrics::radius_xs())
                                            .bg(tokens.signal),
                                    ),
                            )
                        }),
                )
                .when(failed, |d| {
                    let (hover, text) = (colors.element_hover, colors.text);
                    d.child(crate::controls::on_activate(
                        div()
                            .id(("composer-staged-retry", id))
                            .debug_selector(move || format!("composer-staged-retry-{id}"))
                            .flex()
                            .flex_none()
                            .items_center()
                            .gap(metrics::SPACE_2)
                            .h(metrics::ruled_rows(
                                metrics::LAYOUT_MENU_ROW,
                                &[metrics::font_size_xs()],
                                2,
                            ))
                            .px(metrics::SPACE_4)
                            .rounded(metrics::radius_md())
                            .border_1()
                            .border_color(colors.border)
                            .bg(colors.surface_background)
                            .text_color(text)
                            .text_size(metrics::font_size_xs())
                            .font_weight(metrics::font_weight_medium())
                            .cursor_pointer()
                            .key_context(BUTTON_CONTEXT)
                            .tab_stop(true)
                            .focusable()
                            .focus_visible(crate::controls::focus_style(&colors))
                            .hover(move |d| d.bg(hover))
                            .child(
                                crate::icon::Icon::new(crate::icon::IconName::Refresh)
                                    .size(metrics::ICON_SIZE_SM)
                                    .color(text),
                            )
                            .child(t!(l, "composer-staged-retry").into_owned()),
                        cx,
                        move |this, _, cx| this.retry_staged(id, cx),
                    ))
                })
                .child(remove)
        });
        Some(
            div()
                .debug_selector(|| "composer-staged".into())
                .flex()
                .flex_wrap()
                .gap(metrics::SPACE_4)
                .px(metrics::SPACE_4)
                .pt(metrics::SPACE_4)
                .children(chips)
                .into_any_element(),
        )
    }

    /// The line left of Send: what Send does now with the staged files.
    fn staged_hint(&self, files: &[StagedFile], cx: &App) -> Option<String> {
        let count = |f: fn(&StagedState) -> bool| files.iter().filter(|x| f(&x.state)).count();
        let uploading = count(|s| matches!(s, StagedState::Uploading(_)));
        let failed = count(|s| matches!(s, StagedState::Failed(_) | StagedState::Cancelled));
        let ready = count(|s| *s == StagedState::Ready);
        let l = i18n::gpui::localizer(cx);
        if uploading > 0 {
            Some(
                t!(
                    l,
                    "composer-staged-hint-uploading",
                    count = uploading as i64
                )
                .into_owned(),
            )
        } else if failed > 0 {
            Some(t!(l, "composer-staged-hint-failed", count = failed as i64).into_owned())
        } else if ready > 0 {
            Some(t!(l, "composer-staged-hint-ready", count = ready as i64).into_owned())
        } else {
            None
        }
    }

    /// The link editor: a popover with the Text and URL fields, floating at the link's target.
    fn render_link_editor(
        &self,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<gpui::AnyElement> {
        let l = self.link.as_ref()?;
        let theme = cx.theme();
        let colors = *theme.colors();
        let tokens = themes::parla_tokens(theme);
        let error_colour = theme.status().error;
        let valid = l.valid;
        let label = |text: SharedString| {
            div()
                .text_size(metrics::font_size_2xs())
                .font_weight(metrics::font_weight_semibold())
                .text_color(colors.text_muted)
                .child(text)
        };
        let field =
            |id: &'static str, name: SharedString, input: &Entity<TextInput>, invalid: bool| {
                let focused = input.read(cx).focus_handle(cx).is_focused(window);
                div()
                    .flex()
                    .flex_col()
                    .gap(metrics::SPACE_2)
                    .child(label(name.clone()))
                    .child(
                        crate::controls::field_frame(focused, &colors, tokens.border_control)
                            .id(id)
                            .debug_selector(move || id.into())
                            .when(invalid && !focused, |d| d.border_color(error_colour))
                            .child(div().flex_1().min_w_0().child(input.clone())),
                    )
            };
        let message = l.error.map(|e| match e {
            LinkError::Empty => l.strings.empty.clone(),
            LinkError::Invalid => l.strings.invalid.clone(),
        });
        let error = message.map(|m| {
            // Text and a live region, so the message is announced and not only coloured.
            div()
                .id("composer-link-error")
                .debug_selector(|| "composer-link-error".into())
                .role(gpui::Role::Alert)
                .aria_label(m.clone())
                .a11y_synthetic_children(crate::a11y::polite_live_region)
                .text_size(metrics::font_size_xs())
                .text_color(error_colour)
                .child(m)
        });
        let save = crate::controls::compact(
            crate::controls::button(
                "composer-link-save",
                l.strings.save.clone(),
                crate::controls::ButtonKind::Primary,
                valid,
                &colors,
            )
            .debug_selector(|| "composer-link-save".into()),
        );
        let save = if valid {
            crate::controls::on_activate(save, cx, |this, _, cx| {
                this.save_link(cx);
            })
        } else {
            save.aria_label(crate::a11y::disabled_label(
                l.strings.save.clone(),
                true,
                cx.localizer(),
            ))
        };
        let cancel = crate::controls::on_activate(
            crate::controls::compact(
                crate::controls::button(
                    "composer-link-cancel",
                    l.strings.cancel.clone(),
                    crate::controls::ButtonKind::Secondary,
                    true,
                    &colors,
                )
                .debug_selector(|| "composer-link-cancel".into()),
            ),
            cx,
            |this, _, cx| {
                this.close_link(cx);
            },
        );
        let card = div()
            .id("composer-link-editor")
            .debug_selector(|| "composer-link-editor".into())
            .role(gpui::Role::Dialog)
            .aria_label(l.strings.title.clone())
            .track_focus(&l.focus)
            // A press on the card's own ground (a label, a gap) leaves the focus in its field.
            .on_mouse_down(gpui::MouseButton::Left, |_, window, _| {
                window.prevent_default()
            })
            .on_mouse_down_out(cx.listener(|this, _, _, cx| {
                if this.close_link(cx) {
                    this.link_just_closed.closed(());
                }
            }))
            .child(
                popover_frame(&colors)
                    .w(metrics::LAYOUT_POPOVER_MD)
                    .p(metrics::SPACE_6)
                    .gap(metrics::SPACE_5)
                    .child(
                        div()
                            .text_size(metrics::font_size_sm())
                            .font_weight(metrics::font_weight_semibold())
                            .child(l.strings.title.clone()),
                    )
                    .child(field(
                        "composer-link-text",
                        l.strings.text.clone(),
                        &l.text,
                        false,
                    ))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(metrics::SPACE_2)
                            .child(field(
                                "composer-link-url",
                                l.strings.url.clone(),
                                &l.url,
                                l.error.is_some(),
                            ))
                            .children(error),
                    )
                    .child(
                        div()
                            .flex()
                            .justify_end()
                            .gap(metrics::SPACE_4)
                            .child(cancel)
                            .child(save),
                    ),
            )
            .into_any_element();
        // After an edit the input's layout is stale for a frame: the last place stays.
        let bounds = self
            .input
            .read(cx)
            .range_bounds(l.target.clone())
            .or(self.link_anchor.get());
        self.link_anchor.set(bounds);
        Some(float_at(bounds, link_editor_height(), card))
    }

    /// The small card on the link under the caret: its URL and Edit, Copy, Remove and Open.
    fn render_link_card(
        &self,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<gpui::AnyElement> {
        let c = self.link_card.as_ref().filter(|_| self.link_card_shown)?;
        let focus = &self.link_card_focus;
        let in_input = self.input.read(cx).focus_handle(cx).is_focused(window);
        if self.link.is_some() || !(in_input || focus.contains_focused(window, cx)) {
            return None;
        }
        let colors = *cx.theme().colors();
        let this = cx.entity();
        let action = |id: &'static str,
                      icon: crate::icon::IconName,
                      label: SharedString,
                      run: fn(&mut Self, &mut Window, &mut Context<Self>)| {
            let this = this.clone();
            crate::controls::no_focus_on_click(
                crate::controls::icon_button_sized(
                    id,
                    icon,
                    label,
                    crate::controls::IconButtonSize::Small,
                    &colors,
                    move |w, cx| this.update(cx, |c, cx| run(c, w, cx)),
                )
                .debug_selector(move || id.into()),
            )
        };
        let edit_focus = self.link_card_edit.clone();
        let card = popover_frame(&colors)
            .id("composer-link-card")
            .debug_selector(|| "composer-link-card".into())
            .track_focus(focus)
            // A press on the URL or a gap keeps the caret in the message input.
            .on_mouse_down(gpui::MouseButton::Left, |_, window, _| {
                window.prevent_default()
            })
            .role(gpui::Role::Group)
            .aria_label(c.label.clone())
            // The popover's frame as a row: as wide as its content, up to the large width.
            .flex_row()
            .items_center()
            .gap(metrics::SPACE_2)
            .w_auto()
            .max_w(metrics::LAYOUT_POPOVER_LG)
            .px(metrics::SPACE_4)
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_size(metrics::font_size_xs())
                    .text_color(colors.text_muted)
                    .child(c.url.clone()),
            )
            .child(
                action(
                    "composer-link-edit",
                    crate::icon::IconName::Pencil,
                    c.edit.clone(),
                    |this, w, cx| this.edit_link_card(w, cx),
                )
                .track_focus(&edit_focus),
            )
            .child(action(
                "composer-link-copy",
                crate::icon::IconName::Copy,
                c.copy.clone(),
                |this, _, cx| this.copy_link_card(cx),
            ))
            .child(action(
                "composer-link-remove",
                crate::icon::IconName::Trash,
                c.remove.clone(),
                |this, _, cx| this.remove_link_card(cx),
            ))
            .child(action(
                "composer-link-open",
                crate::icon::IconName::External,
                c.open.clone(),
                |this, _, cx| this.open_link_card(cx),
            ))
            .into_any_element();
        let bounds = self
            .input
            .read(cx)
            .range_bounds(c.at.range.clone())
            .or(self.link_card_anchor.get());
        self.link_card_anchor.set(bounds);
        Some(float_at(
            bounds,
            metrics::LAYOUT_ICON_BUTTON_SM + metrics::SPACE_2 * 2.0,
            card,
        ))
    }

    /// The styles the selection has throughout, or the next typed text gets at a caret.
    fn active_styles(&self, cx: &App) -> crate::live_format::StyleSet {
        let i = self.input.read(cx);
        let r = i.selection().range();
        let (styles, pending) = (i.styles(), i.pending_styles());
        StyleKind::ALL
            .into_iter()
            .filter(|k| {
                if r.is_empty() && !k.is_block() {
                    pending.contains(*k)
                } else {
                    styles.covers(&r, *k)
                }
            })
            .fold(Default::default(), |s, k| s.with(k))
    }

    /// The row of formatting buttons above the input: icons of one size, so the row is
    /// narrow enough for the thread panel and wraps rather than clipping.
    fn render_toolbar(&self, a11y: bool, cx: &mut Context<Self>) -> impl IntoElement + use<S> {
        use crate::icon::IconName;
        let colors = *cx.theme().colors();
        let hover = colors.element_selected;
        let text = colors.text;
        let muted = colors.text_muted;
        // A style that is on reads differently from a hover: the soft accent ground and
        // the accent glyph.
        let on_ground = themes::parla_tokens(cx.theme()).signal_soft;
        let on_text = colors.text_accent;
        // The styles of the selection, or of the next typed text at a caret.
        let on = self.active_styles(cx);
        let active = move |f: Format| style_kind(f).is_some_and(|k| on.contains(k));
        let labels = self.toolbar_labels.clone();
        let toggled = |on: bool| {
            if on {
                gpui::Toggled::True
            } else {
                gpui::Toggled::False
            }
        };
        // Tooltips are built when they open: a redraw formats no label.
        let button = |id: &'static str,
                      glyph: gpui::AnyElement,
                      tip: fn(&App) -> String,
                      label: SharedString| {
            div()
                .id(id)
                .role(gpui::Role::Button)
                // Accessible names and states only while assistive technology
                // listens: each boxes the element's properties every redraw, and
                // gpui redraws when it connects.
                .when(a11y, |d| d.aria_label(label))
                .debug_selector(|| id.into())
                .flex()
                .items_center()
                .justify_center()
                .w(themes::metrics::LAYOUT_ICON_BUTTON_SM)
                .h(themes::metrics::text_rows(
                    themes::metrics::layout_row_compact(),
                    &[themes::metrics::font_size_sm()],
                ))
                .flex_none()
                .rounded(metrics::radius_xs())
                .cursor_pointer()
                .text_size(themes::metrics::font_size_sm())
                .text_color(muted)
                .hover(move |d| d.bg(hover).text_color(text))
                .tooltip(crate::reactions::tooltip_lazy(tip))
                .child(glyph)
        };
        let mut row = div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap(metrics::SPACE_1)
            .px(metrics::SPACE_4)
            .pt(metrics::SPACE_3);
        // The board's groups: emphasis | links and blocks | code, split by a
        // short 1 px rule.
        let separator = || {
            div()
                .flex_none()
                .w(gpui::px(1.0))
                .h(metrics::SPACE_6)
                .mx(metrics::SPACE_2)
                .bg(colors.border)
        };
        for (f, id, icon, tip) in [
            (
                Format::Bold,
                "fmt-bold",
                Some(IconName::Bold),
                (|cx: &App| t!(cx, "format-bold").into_owned()) as fn(&App) -> String,
            ),
            (Format::Italic, "fmt-italic", Some(IconName::Italic), |cx| {
                t!(cx, "format-italic").into_owned()
            }),
            (
                Format::Underline,
                "fmt-underline",
                Some(IconName::Underline),
                |cx| t!(cx, "format-underline").into_owned(),
            ),
            (Format::Strike, "fmt-strike", Some(IconName::Strike), |cx| {
                t!(cx, "format-strike").into_owned()
            }),
        ] {
            let glyph = match icon {
                Some(n) => icon_glyph(n),
                None => div()
                    .font_weight(metrics::font_weight_medium())
                    .child("{}")
                    .into_any_element(),
            };
            row = row.child(
                button(id, glyph, tip, labels.get(id))
                    .when(a11y, |d| d.aria_toggled(toggled(active(f))))
                    .when(active(f), |d| d.bg(on_ground).text_color(on_text))
                    .on_click(cx.listener(move |this, _, w, cx| this.format_action(f, w, cx))),
            );
        }
        let link_active = self.link_card.is_some();
        row = row.child(separator()).child(
            button(
                "fmt-link",
                icon_glyph(IconName::Link),
                |cx| t!(cx, "format-link").into_owned(),
                labels.get("fmt-link"),
            )
            // The caret is in a link: the pressed look and state, as for a style that is on.
            .when(a11y, |d| d.aria_toggled(toggled(link_active)))
            .when(link_active, |d| d.bg(on_ground).text_color(on_text))
            .on_click(cx.listener(|this, _, w, cx| {
                // A press outside closed the editor: this press must not reopen it.
                if this.link_just_closed.take(&()) {
                    return;
                }
                this.begin_link(w, cx)
            })),
        );
        for (f, id, icon, tip) in [
            (
                Format::BulletList,
                "fmt-bullets",
                Some(IconName::List),
                (|cx: &App| t!(cx, "format-bullet-list").into_owned()) as fn(&App) -> String,
            ),
            (
                Format::NumberedList,
                "fmt-numbered",
                Some(IconName::ListOrdered),
                |cx| t!(cx, "format-numbered-list").into_owned(),
            ),
            (Format::Quote, "fmt-quote", Some(IconName::Quote), |cx| {
                t!(cx, "format-quote").into_owned()
            }),
        ] {
            let glyph = match icon {
                Some(n) => icon_glyph(n),
                None => div()
                    .font_weight(metrics::font_weight_medium())
                    .child("{}")
                    .into_any_element(),
            };
            row = row.child(
                button(id, glyph, tip, labels.get(id))
                    .when(a11y, |d| d.aria_toggled(toggled(active(f))))
                    .when(active(f), |d| d.bg(on_ground).text_color(on_text))
                    .on_click(cx.listener(move |this, _, w, cx| this.format_action(f, w, cx))),
            );
        }
        row = row.child(separator());
        for (f, id, icon, tip) in [
            (
                Format::Code,
                "fmt-code",
                Some(IconName::Code),
                (|cx: &App| t!(cx, "format-code").into_owned()) as fn(&App) -> String,
            ),
            // The icon set has no code block mark: braces at the icons' visual weight.
            (Format::CodeBlock, "fmt-code-block", None, |cx| {
                t!(cx, "format-code-block").into_owned()
            }),
        ] {
            let glyph = match icon {
                Some(n) => icon_glyph(n),
                None => div()
                    .font_weight(metrics::font_weight_medium())
                    .child("{}")
                    .into_any_element(),
            };
            row = row.child(
                button(id, glyph, tip, labels.get(id))
                    .when(a11y, |d| d.aria_toggled(toggled(active(f))))
                    .when(active(f), |d| d.bg(on_ground).text_color(on_text))
                    .on_click(cx.listener(move |this, _, w, cx| this.format_action(f, w, cx))),
            );
        }
        // The draft in the user's own editor (the `external` icon), a group
        // of its own after the code group.
        // Left out where there is no editor to open (the browser app).
        row.when(crate::external_editor::available(cx), |row| {
            row.child(separator()).child(
                button(
                    "composer-open-in-editor",
                    icon_glyph(IconName::External),
                    |cx| t!(cx, "composer-open-in-editor").into_owned(),
                    labels.get("composer-open-in-editor"),
                )
                .on_click(cx.listener(|this, _, _, cx| this.open_in_editor(cx))),
            )
        })
    }
}

/// The accessible names of the toolbar buttons, by button id. Built when the
/// language changes, so a redraw formats none (cloning one shares its text).
#[derive(Clone)]
struct ToolbarLabels(std::rc::Rc<[(&'static str, SharedString); 11]>);

impl ToolbarLabels {
    fn new(cx: &App) -> Self {
        let l = i18n::gpui::localizer(cx);
        let s = |t: std::borrow::Cow<'_, str>| SharedString::from(t.into_owned());
        Self(std::rc::Rc::new([
            ("fmt-bold", s(t!(l, "format-bold"))),
            ("fmt-italic", s(t!(l, "format-italic"))),
            ("fmt-underline", s(t!(l, "format-underline"))),
            ("fmt-strike", s(t!(l, "format-strike"))),
            ("fmt-link", s(t!(l, "format-link"))),
            ("fmt-bullets", s(t!(l, "format-bullet-list"))),
            ("fmt-numbered", s(t!(l, "format-numbered-list"))),
            ("fmt-quote", s(t!(l, "format-quote"))),
            ("fmt-code", s(t!(l, "format-code"))),
            ("fmt-code-block", s(t!(l, "format-code-block"))),
            (
                "composer-open-in-editor",
                s(t!(l, "composer-open-in-editor")),
            ),
        ]))
    }

    fn get(&self, id: &str) -> SharedString {
        self.0
            .iter()
            .find(|(i, _)| *i == id)
            .map(|(_, s)| s.clone())
            .unwrap_or_default()
    }
}

/// Whether the draft sends text that starts with `/`: the plain text does, and so does
/// the serialized body (a styled first line sends markers in front of it).
fn sends_slash(i: &crate::text_input::TextInput) -> bool {
    i.text().starts_with('/') && (i.styles().is_empty() || i.composed_markup().0.starts_with('/'))
}

/// Runs the editor's waiter on a thread of its own and signals `tx` when it
/// returns. Only the native build starts editors (the web host has none).
#[cfg(feature = "native")]
fn run_waiter(wait: crate::external_editor::Waiter, tx: futures::channel::oneshot::Sender<()>) {
    std::thread::spawn(move || {
        wait();
        let _ = tx.send(());
    });
}

/// No threads here (the browser app), and no editor to wait for: nothing runs.
#[cfg(not(feature = "native"))]
fn run_waiter(_wait: crate::external_editor::Waiter, _tx: futures::channel::oneshot::Sender<()>) {}

/// Horizontal inset of the draft text inside the composer frame; the "is
/// typing" line lines up with it.
const INPUT_INSET_X: gpui::Pixels = metrics::SPACE_5;

/// The name the draft placeholder shows for a conversation: `#name` for a
/// channel (public or private), the plain name otherwise.
pub fn placeholder_conversation(kind: domain::ConversationKind, name: &str) -> Option<String> {
    domain::placeholder_conversation(kind, name)
}

/// The draft placeholder: the conversation's name when the host knows it (the
/// Main board's "Message #design-system"), the generic copy otherwise, and the
/// edit copy while a message is being edited. A thread reply reads "Reply…"
/// (board Thread).
pub(crate) fn placeholder_text(
    editing: bool,
    reply: bool,
    conversation: Option<SharedString>,
    l: &Localizer,
) -> String {
    if editing {
        return t!(l, "composer-edit-placeholder").into_owned();
    }
    if reply {
        return t!(l, "composer-reply-placeholder").into_owned();
    }
    match conversation {
        Some(c) => t!(
            l,
            "composer-placeholder-conversation",
            conversation = c.to_string()
        )
        .into_owned(),
        None => t!(l, "composer-placeholder").into_owned(),
    }
}

impl<S: ComposerSource + 'static> Render for Composer<S> {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // Follows a theme or code-font change, not only typing.
        self.refresh_command_token(cx);
        // A session that ends or a channel the user is not in takes the
        // composer away: the picker goes with it.
        if (self.session.read(cx).read_only()
            || self.session.read(cx).must_join(&self.conversation))
            && self.gif_picker.is_some()
        {
            self.close_gif_picker(cx);
        }
        if self.session.read(cx).read_only() {
            return self.render_read_only(cx).into_any_element();
        }
        if self.session.read(cx).must_join(&self.conversation) {
            self.join_shown = true;
            return self.render_join(cx).into_any_element();
        }
        if let Some(card) = self.render_recorder(window, cx) {
            return card;
        }
        // The join landed while Join had the focus: the draft is waiting.
        if std::mem::take(&mut self.join_shown) && self.join_focus.is_focused(window) {
            self.refocus = true;
        }
        // The Send later refusal is about the staged files: gone with them.
        if matches!(self.notice, Some(Notice::SendLaterFiles)) && self.staged_files(cx).is_empty() {
            self.notice = None;
        }
        let editing = self.editing.is_some();
        // A host's own placeholder (a thread's "Reply…") wins unless editing.
        let placeholder = match (&self.placeholder, editing) {
            (Some(p), false) => p.to_string(),
            _ => placeholder_text(
                editing,
                self.reply_root.is_some(),
                self.session
                    .read(cx)
                    .conversation_placeholder(&self.conversation),
                cx.localizer(),
            ),
        };
        self.input
            .update(cx, |i, _| i.set_placeholder_str(&placeholder));
        if std::mem::take(&mut self.refocus) {
            let h = self.input.read(cx).focus_handle(cx);
            window.defer(cx, move |window, cx| window.focus(&h, cx));
        }
        // Each rises as it opens; closed, its state goes and it rises again.
        let popup = self.popup.as_ref().map(|p| {
            let card = self.render_popup(p, window, cx).into_any_element();
            float_above(rise("completion-rise", card, window, cx))
        });
        self.sync_typing(cx);
        let typing = self.render_typing(cx);
        let presend = self.render_presend(cx);
        let plugin_note = self.render_plugin_note(window, cx);
        let external_banner = self.render_external(cx);
        let edit_strip = self.render_edit_strip(cx);
        let external_text = self.external.as_ref().map(|e| e.shown.clone());
        let max_height = window.viewport_size().height * metrics::SHARE_POPUP_HEIGHT;
        let slash_menu = self.slash.as_ref().map(|m| {
            let card = self
                .render_slash_menu(m, max_height, window, cx)
                .into_any_element();
            float_over(rise("slash-rise", card, window, cx))
        });
        use crate::icon::IconName;
        let toolbar = self.render_toolbar(window.is_a11y_active(), cx);
        let emoji_picker = motion::linger(
            "composer-emoji",
            self.emoji_picker.as_ref(),
            Slide::Above,
            window,
            cx,
        );
        let gif_picker = motion::linger(
            "composer-gif",
            self.gif_picker.as_ref(),
            Slide::Above,
            window,
            cx,
        );
        if let Some((picker, fade)) = &emoji_picker {
            picker.update(cx, |p, cx| p.set_leaving(fade.leaving, cx));
        }
        if let Some((picker, fade)) = &gif_picker {
            picker.update(cx, |p, cx| p.set_leaving(fade.leaving, cx));
        }
        let tools = self.tool_set(cx);
        let (gif_button, record_button) = (tools.gif, tools.record);
        let tool_text = self.join_text.clone();
        let a11y = window.is_a11y_active();
        self.watch_tool_focus(window, cx);
        let focus = self.tool_focus.clone();
        let focused_tool = self.focused_tool(window);
        let later_open = self.send_later.is_some();
        let later = motion::popup("send-later-motion", later_open, Slide::Above, window, cx);
        let later_turn = motion::toggle("send-later-chevron", later_open, window, cx);
        let send_later_menu = match later {
            Some(sample) => {
                // Leaving, it is drawn from the state it closed with.
                if sample.leaving {
                    std::mem::swap(&mut self.send_later, &mut self.send_later_gone);
                }
                let card = self.render_send_later(cx);
                if sample.leaving {
                    std::mem::swap(&mut self.send_later, &mut self.send_later_gone);
                }
                card.map(|card| float_above_end(sample.wrap(card).into_any_element()))
            }
            None => {
                self.send_later_gone = None;
                None
            }
        };
        let show_later = !self.input.read(cx).text().trim().is_empty();
        let slash_notice = self.slash_notice(cx.localizer());
        let slash_open = self.slash_open_label(cx);
        let link_editor = self.render_link_editor(window, cx);
        let link_card = self.render_link_card(window, cx);
        self.take_restored_text(cx);
        let staged = self.staged_files(cx);
        let staged_row = self.render_staged(&staged, cx);
        let snippet_offer = self.render_snippet_offer(window, cx);
        let staged_hint = self.staged_hint(&staged, cx);
        let waiting = self.editing.is_none()
            && staged
                .iter()
                .any(|f| matches!(f.state, StagedState::Uploading(_)));
        let send_enabled = (!waiting
            && (!self.input.read(cx).text().trim().is_empty()
                || (self.editing.is_none()
                    && staged.iter().any(|f| f.state == StagedState::Ready))))
            || self.send_later.is_some()
            || self.link.is_some()
            || self.popup.is_some()
            || self.slash.is_some();
        let can_send_later = self.reply_root.is_none() && self.editing.is_none();
        // The split stays, empty field and all, while its check says "Scheduled".
        let scheduled = crate::copy_feedback::is_copied(&self.scheduled_mark, cx);
        let later_enabled = can_send_later && (show_later || scheduled);
        // How far the chevron is in (1) or out (0), and Send's enabled colour.
        let later_in = crate::motion::toggle(
            "composer-send-later-in",
            show_later || scheduled,
            window,
            cx,
        );
        let send_on = crate::motion::toggle("composer-send-on", send_enabled, window, cx);
        let theme = cx.theme();
        let colors_v = *theme.colors();
        let error = theme.status().error;
        let tokens = themes::parla_tokens(theme);
        let subtle = tokens.text_subtle;
        let colors = &colors_v;
        self.send_ground = colors.element_background.opacity(0.5 + 0.5 * send_on);
        let focused = self.input.read(cx).focus_handle(cx).is_focused(window);
        let border = if focused {
            gpui::transparent_black()
        } else {
            colors.border_strong
        };
        div()
            .key_context(self.key_context.clone())
            // Runs before the pickers' press-outside (crate::menu_toggle).
            .capture_any_mouse_down(cx.listener(|this, _, _, _| {
                this.picker_just_closed.clear();
                this.link_just_closed.clear();
            }))
            .on_action(cx.listener(Self::send))
            .on_action(cx.listener(Self::plain_enter))
            .on_action(cx.listener(Self::newline))
            .on_action(cx.listener(Self::edit_last))
            .on_action(cx.listener(Self::cancel))
            .on_action(cx.listener(Self::toggle_broadcast))
            .on_action(cx.listener(Self::paste))
            // The Edit menu sends the text input's Paste; capture it here so
            // images and files are attached like the composer's own paste key.
            .capture_action(cx.listener(|this, _: &crate::text_input::Paste, w, cx| {
                if this.paste_clipboard(w, cx) {
                    cx.stop_propagation();
                }
            }))
            .on_action(cx.listener(Self::accept_completion))
            .on_action(cx.listener(Self::focus_previous))
            .on_action(cx.listener(Self::picker_down))
            .on_action(cx.listener(|this, _: &Bold, w, cx| this.format_action(Format::Bold, w, cx)))
            .on_action(
                cx.listener(|this, _: &Italic, w, cx| this.format_action(Format::Italic, w, cx)),
            )
            .on_action(cx.listener(|this, _: &Underline, w, cx| {
                this.format_action(Format::Underline, w, cx)
            }))
            .on_action(
                cx.listener(|this, _: &Strike, w, cx| this.format_action(Format::Strike, w, cx)),
            )
            .on_action(cx.listener(|this, _: &Code, w, cx| this.format_action(Format::Code, w, cx)))
            .on_action(cx.listener(|this, _: &CodeBlock, w, cx| {
                this.format_action(Format::CodeBlock, w, cx)
            }))
            .on_action(
                cx.listener(|this, _: &Quote, w, cx| this.format_action(Format::Quote, w, cx)),
            )
            .on_action(cx.listener(|this, _: &BulletList, w, cx| {
                this.format_action(Format::BulletList, w, cx)
            }))
            .on_action(cx.listener(|this, _: &NumberedList, w, cx| {
                this.format_action(Format::NumberedList, w, cx)
            }))
            .on_action(cx.listener(Self::link_action))
            .on_action(cx.listener(Self::send_later_action))
            .when(crate::external_editor::available(cx), |d| {
                d.on_action(cx.listener(|this, _: &OpenInEditor, _, cx| this.open_in_editor(cx)))
            })
            .relative()
            .w_full()
            .px(metrics::SPACE_7)
            .pt(metrics::SPACE_2)
            .pb(metrics::SPACE_6)
            // A thread panel lays the composer out with its own padding
            // (board Thread: 0 16 16; PopoutThread: 8 20 16).
            .when_some(self.outer_pad, |d, (t, r, b, l)| d.pt(t).pr(r).pb(b).pl(l))
            .bg(self.ground(colors))
            .children(popup)
            .children(slash_menu)
            .children(typing)
            .children(presend)
            .children(plugin_note)
            .child(
                div()
                    .debug_selector(|| "composer-frame".into())
                    .w_full()
                    .min_h(themes::metrics::LAYOUT_COMPOSER_MIN)
                    .flex()
                    .flex_col()
                    .overflow_hidden()
                    .rounded(themes::metrics::radius_lg())
                    .border_1()
                    .border_color(border)
                    .bg(colors.surface_background)
                    .when(focused, |d| d.shadow(crate::controls::ring(colors)))
                    .when(!focused, |d| {
                        d.shadow(crate::controls::shadow(crate::controls::Shadow::Sm))
                    })
                    .child(toolbar)
                    .children(link_editor)
                    .children(link_card)
                    .children(edit_strip)
                    .children(external_banner)
                    .children(snippet_offer)
                    .children(staged_row)
                    .child(
                        div()
                            .debug_selector(|| "composer-input".into())
                            .w_full()
                            .min_h(themes::metrics::LAYOUT_INPUT_MIN)
                            .px(INPUT_INSET_X)
                            .py(metrics::SPACE_4)
                            // Read-only while the draft is out in an editor:
                            // its text, not the input.
                            .map(|d| match external_text {
                                Some(t) => d.child(
                                    div()
                                        .debug_selector(|| "composer-external-text".into())
                                        // Keeps the composer's focus (and its
                                        // Send, Escape) with no text entry.
                                        .track_focus(&self.input.read(cx).focus_handle(cx))
                                        .text_color(colors.text_muted)
                                        .child(t),
                                ),
                                None => d.child(self.input.clone()),
                            }),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .items_center()
                            .gap(themes::metrics::SPACE_1)
                            .px(metrics::SPACE_4)
                            .pt(metrics::SPACE_2)
                            .pb(metrics::SPACE_4)
                            .text_size(themes::metrics::text_xs())
                            .text_color(colors.text_muted)
                            // One handler for the tools' Enter and Space, and only
                            // while one of them holds the focus: listeners are
                            // boxed on every redraw.
                            .when(focused_tool.is_some(), |d| {
                                d.on_key_down(cx.listener(
                                    |this, ev: &gpui::KeyDownEvent, w, cx| {
                                        this.press_focused_tool(ev, w, cx)
                                    },
                                ))
                            })
                            // The board's tools: a round, sunken "+" for attach,
                            // then the pickers, a rule and the commands.
                            .when(tools.attach, |d| {
                                let attach = action_button(
                                    "composer-attach",
                                    IconName::Plus,
                                    themes::metrics::ICON_SIZE_MD,
                                    |cx| t!(cx, "composer-attach").into_owned(),
                                    a11y.then(|| tool_text.attach.clone()),
                                    None,
                                    colors,
                                )
                                .rounded(themes::metrics::radius_full())
                                .bg(tokens.bg_sunken);
                                d.child(crate::controls::on_activate(attach, cx, |this, _, cx| {
                                    this.attach(cx)
                                }))
                            })
                            .child(
                                div()
                                    .relative()
                                    .child(
                                        action_button(
                                            "composer-emoji",
                                            IconName::Smile,
                                            themes::metrics::ICON_SIZE_LG,
                                            |cx| t!(cx, "composer-emoji").into_owned(),
                                            a11y.then(|| tool_text.emoji.clone()),
                                            Some((&focus.emoji, focused_tool == Some(0))),
                                            colors,
                                        )
                                        // On press, not click: an outside press has just closed
                                        // the open picker, and this one must not reopen it.
                                        .on_mouse_down(
                                            gpui::MouseButton::Left,
                                            cx.listener(|this, _, w, cx| {
                                                // Keep the focus where it is: the
                                                // picker takes it, not this button.
                                                w.prevent_default();
                                                if !this.picker_just_closed.take(&PickerKind::Emoji)
                                                {
                                                    this.toggle_emoji_picker(w, cx);
                                                }
                                            }),
                                        )
                                        // AXPress needs a press action, which a mouse-down
                                        // handler alone does not give (PAR-145).
                                        // Only while assistive technology listens: the
                                        // listener is boxed every redraw.
                                        .when(a11y, |d| {
                                            let this = cx.entity().downgrade();
                                            d.on_a11y_action(
                                                gpui::AccessibleAction::Click,
                                                move |_, w, cx| {
                                                    this.update(cx, |c, cx| {
                                                        c.toggle_emoji_picker(w, cx)
                                                    })
                                                    .ok();
                                                },
                                            )
                                        }),
                                    )
                                    .when_some(emoji_picker, |d, (p, fade)| {
                                        d.child(float_above_button(
                                            fade.wrap(
                                                div()
                                                    .debug_selector(|| {
                                                        "composer-emoji-picker".into()
                                                    })
                                                    .id("composer-emoji-picker")
                                                    .pb(metrics::SPACE_2)
                                                    // A leaving picker is drawn and nothing else.
                                                    .when(!fade.leaving, |d| {
                                                        d.role(gpui::Role::Dialog)
                                                            .aria_label(tool_text.emoji.clone())
                                                            .on_mouse_down_out(cx.listener(
                                                                |this, _, _, cx| {
                                                                    this.close_emoji_picker_by_click(cx)
                                                                },
                                                            ))
                                                    })
                                                    .child(p),
                                            ),
                                        ))
                                    }),
                            )
                            .when(gif_button, |d| {
                                d.child(
                                    div()
                                        .relative()
                                        .child(
                                            action_button(
                                                "composer-gif",
                                                IconName::Gif,
                                                themes::metrics::ICON_SIZE_LG,
                                                |cx| t!(cx, "composer-gif").into_owned(),
                                                a11y.then(|| tool_text.gif.clone()),
                                                Some((&focus.gif, focused_tool == Some(1))),
                                                colors,
                                            )
                                            // On press, not click: an outside press has
                                            // just closed the picker, and this one must
                                            // not reopen it.
                                            .on_mouse_down(
                                                gpui::MouseButton::Left,
                                                cx.listener(|this, _, w, cx| {
                                                    // Keep the focus where it is: the
                                                    // picker takes it, not this button.
                                                    w.prevent_default();
                                                    if !this
                                                        .picker_just_closed
                                                        .take(&PickerKind::Gif)
                                                    {
                                                        this.toggle_gif_picker(w, cx);
                                                    }
                                                }),
                                            )
                                            // AXPress needs a press action (PAR-145).
                                            .when(
                                                a11y,
                                                |d| {
                                                    let this = cx.entity().downgrade();
                                                    d.on_a11y_action(
                                                        gpui::AccessibleAction::Click,
                                                        move |_, w, cx| {
                                                            this.update(cx, |c, cx| {
                                                                c.toggle_gif_picker(w, cx)
                                                            })
                                                            .ok();
                                                        },
                                                    )
                                                },
                                            ),
                                        )
                                        .when_some(gif_picker, |d, (p, fade)| {
                                            d.child(float_above_button(
                                                fade.wrap(
                                                    div()
                                                        .debug_selector(|| {
                                                            "composer-gif-picker".into()
                                                        })
                                                        .id("composer-gif-picker")
                                                        .pb(metrics::SPACE_2)
                                                        // A leaving picker is drawn and nothing else.
                                                        .when(!fade.leaving, |d| {
                                                            d.role(gpui::Role::Dialog)
                                                                .aria_label(tool_text.gif.clone())
                                                                .on_mouse_down_out(cx.listener(
                                                                    |this, _, _, cx| {
                                                                        this.close_gif_picker_by_click(
                                                                            cx,
                                                                        )
                                                                    },
                                                                ))
                                                        })
                                                        .child(p),
                                                ),
                                            ))
                                        }),
                                )
                            })
                            .child(
                                action_button(
                                    "composer-mention",
                                    IconName::At,
                                    themes::metrics::ICON_SIZE_LG,
                                    |cx| t!(cx, "composer-mention").into_owned(),
                                    a11y.then(|| tool_text.mention.clone()),
                                    Some((&focus.mention, focused_tool == Some(2))),
                                    colors,
                                )
                                .on_click(
                                    cx.listener(|this, _, _, cx| this.insert_trigger("@", cx)),
                                ),
                            )
                            .child(
                                div()
                                    .debug_selector(|| "composer-tools-sep".into())
                                    .w_px()
                                    .h(themes::metrics::SPACE_6)
                                    .mx(themes::metrics::SPACE_1)
                                    .bg(colors.border),
                            )
                            .when(record_button, |d| {
                                d.child(
                                    action_button(
                                        "composer-record",
                                        IconName::Mic,
                                        themes::metrics::ICON_SIZE_LG,
                                        |cx| t!(cx, "composer-record").into_owned(),
                                        a11y.then(|| tool_text.record.clone()),
                                        Some((&focus.record, focused_tool == Some(3))),
                                        colors,
                                    )
                                    .on_click(cx.listener(|this, _, _, cx| this.open_recorder(cx))),
                                )
                            })
                            .child(
                                action_button(
                                    "composer-commands",
                                    IconName::Zap,
                                    themes::metrics::ICON_SIZE_LG,
                                    |cx| t!(cx, "composer-commands").into_owned(),
                                    a11y.then(|| tool_text.commands.clone()),
                                    Some((&focus.commands, focused_tool == Some(4))),
                                    colors,
                                )
                                .on_click(
                                    cx.listener(|this, _, _, cx| this.insert_trigger("/", cx)),
                                ),
                            )
                            .child(
                                div()
                                    .debug_selector(|| "composer-staged-hint".into())
                                    .flex_1()
                                    .min_w_0()
                                    // Narrow padding: with the board's 20 px gutter a
                                    // 270 px thread composer still keeps Send on the row.
                                    .px(themes::metrics::SPACE_2)
                                    .text_color(subtle)
                                    // One line always: a long hint ends in an ellipsis.
                                    .truncate()
                                    .when(staged_hint.is_none(), |d| {
                                        d.flex().flex_wrap().items_center().h(
                                            themes::metrics::text_rows(
                                                themes::metrics::layout_row_compact(),
                                                &[themes::metrics::font_size_xs()],
                                            ),
                                        )
                                    })
                                    .when_some(staged_hint.clone(), |d, h| {
                                        d.child(SharedString::from(h))
                                    })
                                    // The whole hint or none of it: a one-line box in which
                                    // a hint that does not fit wraps below the spacer, out
                                    // of view, instead of clipping mid-word. The auto margin
                                    // right-aligns it.
                                    .when(staged_hint.is_none(), |d| {
                                        d.child(div().w(themes::metrics::SPACE_1).h(
                                            themes::metrics::text_rows(
                                                themes::metrics::layout_row_compact(),
                                                &[themes::metrics::font_size_xs()],
                                            ),
                                        ))
                                        .child(
                                            self.footer_glyphs()
                                                .capped_row(colors.border, subtle)
                                                .flex_none()
                                                .ml_auto(),
                                        )
                                    }),
                            )
                            // The board's split send: the icon sends, the
                            // chevron half opens Send later.
                            .child(
                                div()
                                    .relative()
                                    .flex_none()
                                    .child(
                                        div()
                                            .debug_selector(|| "composer-send-group".into())
                                            .flex()
                                            .flex_none()
                                            .items_center()
                                            .rounded(themes::metrics::radius_md())
                                            .overflow_hidden()
                                            .child(crate::controls::on_activate(
                                                crate::controls::button_frame(
                                                    "composer-send",
                                                    crate::controls::ButtonKind::Primary,
                                                    send_enabled,
                                                    colors,
                                                )
                                                .debug_selector(|| "composer-send".into())
                                                .role(gpui::Role::Button)
                                                .aria_label(if editing {
                                                    t!(cx, "composer-save").into_owned()
                                                } else {
                                                    t!(cx, "composer-send").into_owned()
                                                })
                                                .tooltip(crate::reactions::tooltip_lazy(
                                                    move |cx| {
                                                        if editing {
                                                            t!(cx, "composer-save").into_owned()
                                                        } else {
                                                            t!(cx, "composer-send").into_owned()
                                                        }
                                                    },
                                                ))
                                                .rounded(themes::metrics::SPACE_0)
                                                .border_color(gpui::transparent_black())
                                                .min_h(themes::metrics::layout_row_compact())
                                                .py_0()
                                                .px(themes::metrics::SPACE_5)
                                                .bg(self.send_ground)
                                                .child(
                                                    crate::icon::Icon::new(if editing {
                                                        IconName::Check
                                                    } else {
                                                        IconName::Send
                                                    })
                                                    .size(themes::metrics::ICON_SIZE_BASE)
                                                    .color(colors.text_on_accent),
                                                ),
                                                cx,
                                                |this, w, cx| {
                                                    this.send(&Send, w, cx);
                                                    this.refocus = true;
                                                    cx.notify();
                                                },
                                            ))
                                            .when(later_in > 0.0, |d| {
                                                let half = div()
                                                    .flex()
                                                    .flex_none()
                                                    .child(
                                                        div()
                                                            .debug_selector(|| {
                                                                "composer-send-split".into()
                                                            })
                                                            .w_px()
                                                            .h(themes::metrics::layout_row_compact())
                                                            .bg(themes::parla_tokens(cx.theme())
                                                                .on_accent_divider),
                                                    )
                                                    .child(crate::controls::on_activate(
                                                        crate::controls::button_frame(
                                                            "composer-send-later",
                                                            crate::controls::ButtonKind::Primary,
                                                            later_enabled,
                                                            colors,
                                                        )
                                                        .debug_selector(|| {
                                                            "composer-send-later".into()
                                                        })
                                                        .role(gpui::Role::Button)
                                                        .aria_label(
                                                            t!(cx, "send-later-button")
                                                                .into_owned(),
                                                        )
                                                        .tooltip(crate::reactions::tooltip_lazy(
                                                            |cx| {
                                                                t!(cx, "send-later-button")
                                                                    .into_owned()
                                                            },
                                                        ))
                                                        .rounded(themes::metrics::SPACE_0)
                                                        .border_color(gpui::transparent_black())
                                                        .min_h(themes::metrics::layout_row_compact())
                                                        .py_0()
                                                        .px(themes::metrics::SPACE_3)
                                                        // The check takes the chevron's place;
                                                        // only the chevron turns.
                                                        .child(if crate::copy_feedback::is_copied(
                                                            &self.scheduled_mark,
                                                            cx,
                                                        ) {
                                                            crate::copy_feedback::glyph(
                                                                &self.scheduled_mark,
                                                                IconName::ChevDown,
                                                                themes::metrics::ICON_SIZE_SM,
                                                                colors.text_on_accent,
                                                                // On the accent fill the status
                                                                // green does not read.
                                                                colors.text_on_accent,
                                                                cx,
                                                            )
                                                        } else {
                                                            crate::icon::Icon::new(IconName::ChevDown)
                                                                .size(themes::metrics::ICON_SIZE_SM)
                                                                .color(colors.text_on_accent)
                                                                .rotate(gpui::Radians(
                                                                    later_turn
                                                                        * std::f32::consts::PI,
                                                                ))
                                                                .into_any_element()
                                                        })
                                                        .when(scheduled, |d| {
                                                            d.children(
                                                                crate::copy_feedback::live_region_saying(
                                                                    &self.scheduled_mark,
                                                                    t!(cx, "success-mark-scheduled")
                                                                        .into_owned()
                                                                        .into(),
                                                                    cx,
                                                                ),
                                                            )
                                                        }),
                                                        cx,
                                                        |this, w, cx| {
                                                            this.send_later_action(
                                                                &SendLater, w, cx,
                                                            )
                                                        },
                                                    ));
                                                d.child(arriving(half, later_in))
                                            }),
                                    )
                                    // A zero-size point at the chevron's top right
                                    // corner; the menu grows up and left from it.
                                    .when_some(send_later_menu, |d, menu| {
                                        d.child(div().absolute().top_0().right_0().child(menu))
                                    }),
                            ),
                    ),
            )
            .when_some(
                self.notice.as_ref().map(|n| n.text(cx.localizer())),
                |d, n| {
                    d.child(
                        div()
                            .flex()
                            .items_center()
                            .gap(metrics::SPACE_4)
                            .text_size(themes::metrics::text_xs())
                            .child(div().text_color(error).child(n))
                            // A paste too large for a snippet can still go as a file.
                            .when(self.oversized.is_some(), |d| {
                                d.child(crate::controls::on_activate(
                                    div()
                                        .id("composer-paste-as-file")
                                        .key_context(BUTTON_CONTEXT)
                                        .debug_selector(|| "composer-paste-as-file".into())
                                        .px(metrics::SPACE_2)
                                        .rounded(metrics::radius_sm())
                                        .text_color(colors.text_accent)
                                        .cursor_pointer()
                                        .tab_stop(true)
                                        .focusable()
                                        .focus_visible(crate::controls::focus_style(colors))
                                        .child(t!(cx, "snippet-attach-as-file").into_owned()),
                                    cx,
                                    |this, _, cx| this.attach_oversized_paste(cx),
                                ))
                            }),
                    )
                },
            )
            .when_some(slash_notice, |d, n| {
                d.child(
                    div()
                        .flex()
                        .gap(metrics::SPACE_4)
                        .pt(metrics::SPACE_2)
                        .text_size(themes::metrics::text_xs())
                        .child(div().text_color(error).child(n))
                        .when_some(slash_open, |d, label| {
                            d.child(
                                div()
                                    .id("composer-open-in-provider")
                                    .text_color(colors.text_accent)
                                    .child(label)
                                    .on_click(
                                        cx.listener(|this, _, _, cx| this.open_in_provider(cx)),
                                    ),
                            )
                        }),
                )
            })
            .when(self.reply_root.is_some(), |d| {
                let label = self.session.read(cx).conversation_label(&self.conversation);
                let aria = match &label {
                    Some(name) => {
                        t!(cx, "composer-broadcast-to", conversation = name.as_str()).into_owned()
                    }
                    None => t!(cx, "composer-broadcast").into_owned(),
                };
                d.child(crate::controls::on_activate(
                    div()
                        .id("composer-broadcast")
                        .debug_selector(|| "composer-broadcast".to_string())
                        .role(gpui::Role::CheckBox)
                        .aria_label(aria)
                        .aria_toggled(if self.broadcast {
                            gpui::Toggled::True
                        } else {
                            gpui::Toggled::False
                        })
                        .pt(metrics::SPACE_2)
                        .flex()
                        .items_center()
                        .gap(themes::metrics::SPACE_2)
                        .text_size(themes::metrics::font_size_sm())
                        .text_color(colors.text_muted)
                        .key_context(BUTTON_CONTEXT)
                        .tab_stop(true)
                        .focusable()
                        .focus_visible(crate::controls::focus_style(colors))
                        .cursor_pointer()
                        .child(
                            div()
                                .debug_selector(|| "composer-broadcast-checkbox".to_string())
                                .child(crate::controls::check_box_small(
                                    "composer-broadcast-check",
                                    self.broadcast,
                                    colors,
                                    tokens.border_control,
                                )),
                        )
                        .children(match label {
                            Some(name) => vec![
                                div()
                                    .child(t!(cx, "composer-broadcast-prefix").into_owned())
                                    .into_any_element(),
                                div()
                                    .font_weight(themes::metrics::font_weight_semibold())
                                    .text_color(colors.text)
                                    .child(name)
                                    .into_any_element(),
                            ],
                            None => vec![
                                div()
                                    .child(t!(cx, "composer-broadcast").into_owned())
                                    .into_any_element(),
                            ],
                        }),
                    cx,
                    |this, w, cx| this.toggle_broadcast(&ToggleBroadcast, w, cx),
                ))
            })
            .into_any_element()
    }
}

/// `card`, rising as it opens, at its full size. Called only while it is shown.
fn rise(
    id: &'static str,
    card: gpui::AnyElement,
    window: &mut Window,
    cx: &mut App,
) -> gpui::AnyElement {
    match motion::popup(id, true, Slide::Above, window, cx) {
        Some(sample) => sample.flat().wrap(card).into_any_element(),
        None => card,
    }
}

/// Floats `card` above the composer (the board's anchored popovers): it takes
/// no layout space, sits at the top of the composer and grows upward over the
/// timeline. When there is no room above (a composer at the top of the
/// window), it flips below its anchor instead.
fn float_above(card: gpui::AnyElement) -> gpui::AnyElement {
    gpui::deferred(
        gpui::anchored()
            .anchor(gpui::Anchor::BottomLeft)
            .offset(gpui::point(gpui::px(0.0), -themes::metrics::SPACE_2))
            .snap_to_window_with_margin(themes::metrics::SPACE_2)
            .child(div().occlude().child(card)),
    )
    .into_any_element()
}

/// Floats a picker above the button it opens from, left-aligned to it.
fn float_above_button(card: impl IntoElement) -> gpui::Deferred {
    gpui::deferred(
        gpui::anchored()
            .anchor(gpui::Anchor::BottomLeft)
            // Above the button: the anchor is below it.
            .offset(gpui::point(
                gpui::px(0.),
                -themes::metrics::layout_row_compact(),
            ))
            .snap_to_window_with_margin(themes::metrics::SPACE_2)
            .child(card),
    )
    .beyond_window()
}

/// Floats `card` above the parent's position, right-aligned to it (the Send
/// later menu over its chevron). It flips when it would leave the window.
fn float_above_end(card: gpui::AnyElement) -> gpui::AnyElement {
    gpui::deferred(
        gpui::anchored()
            .anchor(gpui::Anchor::BottomRight)
            .offset(gpui::point(gpui::px(0.0), -themes::metrics::SPACE_2))
            .child(div().occlude().child(card)),
    )
    .into_any_element()
}

/// `el` as it comes and goes: faded and `SPACE_2` to the right while `shown`
/// is under 1.
fn arriving(el: gpui::Div, shown: f32) -> gpui::Div {
    el.relative()
        .left(metrics::SPACE_2 * (1.0 - shown))
        .opacity(shown)
}

/// Floats `card` above the composer at the composer's own width: a zero-height
/// line at the composer's top carries it, so it takes no layout space.
fn float_over(card: gpui::AnyElement) -> gpui::AnyElement {
    div()
        .relative()
        .w_full()
        .h_0()
        .child(gpui::deferred(
            div()
                .absolute()
                .left_0()
                .right_0()
                .bottom(metrics::SPACE_2)
                .occlude()
                .child(card),
        ))
        .into_any_element()
}

/// Floats `card` at `bounds` (window coordinates; a link or a selection): above its top
/// edge, or below its bottom edge when less than `height` is free above it. With no bounds
/// (not painted yet) it floats above the composer like the other menus.
fn float_at(
    bounds: Option<gpui::Bounds<Pixels>>,
    height: Pixels,
    card: gpui::AnyElement,
) -> gpui::AnyElement {
    let Some(b) = bounds else {
        return float_above(card);
    };
    let above = b.origin.y >= height;
    let (anchor, at, dy) = if above {
        (gpui::Anchor::BottomLeft, b.origin, -metrics::SPACE_2)
    } else {
        (gpui::Anchor::TopLeft, b.bottom_left(), metrics::SPACE_2)
    };
    gpui::deferred(
        gpui::anchored()
            .position(at)
            .anchor(anchor)
            .offset(gpui::point(gpui::px(0.0), dy))
            .snap_to_window_with_margin(metrics::SPACE_2)
            .child(div().occlude().child(card)),
    )
    .into_any_element()
}

/// About how tall the link editor is, to choose above or below its target: the title, two
/// labelled fields, a message line and the buttons, with the card's padding.
fn link_editor_height() -> Pixels {
    let field = metrics::layout_row_compact() + metrics::SPACE_2 + metrics::LAYOUT_INPUT_MIN;
    metrics::SPACE_2 * 2.0
        + metrics::SPACE_6 * 2.0
        + metrics::SPACE_5 * 4.0
        + metrics::layout_row_compact() * 3.0
        + field * 2.0
}

/// The raised card the composer's floating menus sit in (board `.popover`).
fn popover_frame(colors: &themes::ThemeColors) -> gpui::Div {
    div()
        .flex()
        .flex_col()
        .w(themes::metrics::LAYOUT_POPOVER_SEND_LATER)
        .py(themes::metrics::SPACE_2)
        .rounded(themes::metrics::radius_lg())
        .border_1()
        .border_color(colors.border)
        .bg(colors.elevated_surface_background)
        .text_color(colors.text)
        .shadow(crate::controls::shadow(crate::controls::Shadow::Lg))
}

/// An icon of the composer's rows, in the muted text colour of its button (the
/// button's hover colour does not reach an svg, so it stays muted).
fn icon_glyph(name: crate::icon::IconName) -> gpui::AnyElement {
    crate::icon::Icon::new(name)
        .size(themes::metrics::ICON_SIZE_MD)
        .into_any_element()
}

/// An icon button of the composer's action row, as the board draws them.
fn action_button(
    id: &'static str,
    icon: crate::icon::IconName,
    icon_size: Pixels,
    tip: fn(&App) -> String,
    name: Option<SharedString>,
    focus: Option<(&FocusHandle, bool)>,
    colors: &themes::ThemeColors,
) -> gpui::Stateful<gpui::Div> {
    let hover = colors.element_selected;
    let d = div().id(id).role(gpui::Role::Button);
    // `name` is given only while assistive technology listens: it boxes the
    // element's properties every redraw, and gpui redraws when it connects.
    let d = match name {
        Some(n) => d.aria_label(n),
        None => d,
    };
    // A tracked tool draws its ring and takes Enter only while it holds the
    // focus (the composer repaints when it moves): each is boxed every redraw.
    let (d, ring) = match focus {
        Some((f, focused)) => (d.track_focus(f), focused),
        None => (d.focusable(), true),
    };
    d.tab_stop(true)
        .when(ring, |d| {
            d.key_context(BUTTON_CONTEXT)
                .focus_visible(crate::controls::focus_style(colors))
        })
        .debug_selector(|| id.into())
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .w(themes::metrics::layout_row_compact())
        .h(themes::metrics::layout_row_compact())
        .rounded(metrics::radius_xs())
        .cursor_pointer()
        .hover(move |d| d.bg(hover))
        .tooltip(crate::reactions::tooltip_lazy(tip))
        .child(crate::icon::Icon::new(icon).size(icon_size))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn en() -> Localizer {
        let pref = i18n::LocalePref::Code("en".parse().unwrap());
        i18n::Localizer::new(
            i18n::chain(&pref, &[], i18n::LocaleSet::embedded()),
            &[crate::catalog()],
        )
        .unwrap()
    }

    #[test]
    fn the_draft_names_the_open_conversation() {
        let l = en();
        assert_eq!(
            placeholder_conversation(domain::ConversationKind::Channel, "design-system").as_deref(),
            Some("#design-system")
        );
        assert_eq!(
            placeholder_conversation(domain::ConversationKind::Direct, "Aiko").as_deref(),
            Some("Aiko")
        );
        assert_eq!(
            placeholder_conversation(domain::ConversationKind::Channel, ""),
            None
        );
        assert_eq!(
            placeholder_text(false, false, Some("#design-system".into()), &l),
            "Message #design-system"
        );
        assert_eq!(placeholder_text(false, false, None, &l), "Write a message");
        // A reply and an edit keep their own copy.
        assert_eq!(
            placeholder_text(false, true, Some("#design-system".into()), &l),
            "Reply\u{2026}"
        );
        assert_eq!(
            placeholder_text(true, false, Some("#design-system".into()), &l),
            "Edit message"
        );
    }
}
