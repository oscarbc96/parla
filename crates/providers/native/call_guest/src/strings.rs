//! Every sentence the page shows, resolved from Fluent catalogs (`i18n/<code>.ftl`, embedded) in
//! the browser's language. No GPUI and no ICU: only `fluent-bundle`, so the call module stays
//! small. The locale is chosen once at start from `navigator.languages` ([`negotiate`]); every
//! [`Text`] then formats through it, with placeholders and plurals done by Fluent.

use std::cell::RefCell;
use std::rc::Rc;

use fluent_bundle::{FluentArgs, FluentBundle, FluentResource};
use unic_langid::LanguageIdentifier;

/// The locales the page speaks; the first is the source and the fallback.
pub const LOCALES: [&str; 3] = ["en", "es", "ca"];

/// What a missing message renders as, so a gap is visible and testable.
pub const MISSING: &str = "[missing message]";

const EN: &str = include_str!("../i18n/en.ftl");
const ES: &str = include_str!("../i18n/es.ftl");
const CA: &str = include_str!("../i18n/ca.ftl");

macro_rules! texts {
    ($($k:ident => $id:expr,)*) => {
        /// A sentence of the page.
        #[derive(Clone, Copy, Debug, PartialEq, Eq)]
        pub enum Text { $($k,)* }

        impl Text {
            /// Every text, for tests and for filling the page.
            pub const ALL: &'static [Text] = &[$(Text::$k,)*];

            /// The message id in the catalogs.
            pub fn id(self) -> &'static str {
                match self { $(Text::$k => $id,)* }
            }
        }
    };
}

texts! {
    Title => "title",
    Heading => "heading",
    NameLabel => "name-label",
    NameHint => "name-hint",
    CheckDevices => "check-devices",
    DevicesOk => "devices-ok",
    DevicesBlocked => "devices-blocked",
    MicOn => "mic-on",
    MicOff => "mic-off",
    CameraOn => "camera-on",
    CameraOff => "camera-off",
    Join => "join",
    Joining => "joining",
    Waiting => "waiting",
    Connecting => "connecting",
    InCall => "in-call",
    People => "people",
    GuestSuffix => "guest-suffix",
    You => "you",
    Leave => "leave",
    Denied => "denied",
    Removed => "removed",
    Ended => "ended",
    Left => "left",
    LinkInvalid => "link-invalid",
    Unavailable => "unavailable",
    Failed => "failed",
    RateLimited => "rate-limited",
    Network => "network",
    NameEmpty => "name-empty",
    NameTooLong => "name-too-long",
    NameControl => "name-control",
    Unsupported => "unsupported",
    UseAnotherBrowser => "use-another-browser",
    MissingWebCodecs => "missing-web-codecs",
    MissingAudioWorklet => "missing-audio-worklet",
    MissingWebAssembly => "missing-web-assembly",
    MissingMedia => "missing-media",
    MissingTrackProcessor => "missing-track-processor",
    MissingWebSocket => "missing-web-socket",
    Encrypted => "encrypted",
    NotEncrypted => "not-encrypted",
    Securing => "securing",
    WaitingForKeys => "waiting-for-keys",
    CantDecrypt => "cant-decrypt",
    Someone => "someone",
    Retry => "retry",
    Verify => "verify",
    HideVerify => "hide-verify",
    VerifyIntro => "verify-intro",
    SafetyCode => "safety-code",
    CodesDiffer => "codes-differ",
    Fingerprint => "fingerprint",
    FingerprintHint => "fingerprint-hint",
    NotSecured => "not-secured",
    EncryptionUnsupported => "encryption-unsupported",
    Live => "live",
    Watching => "watching",
    OnStage => "on-stage",
    RaiseHand => "raise-hand",
    LowerHand => "lower-hand",
    Reactions => "reactions",
    YouAreOnStage => "you-are-on-stage",
    BackInAudience => "back-in-audience",
    Unmute => "unmute",
    TurnOnCamera => "turn-on-camera",
    Close => "close",
    Questions => "questions",
    AskLabel => "ask-label",
    AskAnonymously => "ask-anonymously",
    Ask => "ask",
    Anonymous => "anonymous",
    Answered => "answered",
    Dismissed => "dismissed",
    Upvote => "upvote",
    NoQuestions => "no-questions",
    QuestionEmpty => "question-empty",
    QuestionTooLong => "question-too-long",
    QuestionControl => "question-control",
    QuestionTooSoon => "question-too-soon",
    NothingSentYet => "nothing-sent-yet",
    WaitingHint => "waiting-hint",
    StepAdmit => "step-admit",
    StepDevices => "step-devices",
    JoinAndListen => "join-and-listen",
    TitleDenied => "title-denied",
    TitleRemoved => "title-removed",
    TitleEnded => "title-ended",
    TitleLeft => "title-left",
    TitleLinkInvalid => "title-link-invalid",
    TitleUnavailable => "title-unavailable",
    TitleFailed => "title-failed",
    TitleNotSecured => "title-not-secured",
    TitleEncryptionUnsupported => "title-encryption-unsupported",
    Rejoin => "rejoin",
    TryAgain => "try-again",
    CopyLink => "copy-link",
    LinkCopied => "link-copied",
    CopyFailed => "copy-failed",
    AskForNewLink => "ask-for-new-link",
    MicMuted => "mic-muted",
}

fn source(code: &str) -> &'static str {
    match code {
        "es" => ES,
        "ca" => CA,
        _ => EN,
    }
}

/// The best of [`LOCALES`] for the languages a browser lists, most wanted first (BCP 47 tags
/// such as `es-MX`): the first whose language the page speaks; English when none is.
pub fn negotiate(requested: &[&str]) -> &'static str {
    requested
        .iter()
        .find_map(|tag| {
            let lang = tag.split(['-', '_']).next().unwrap_or_default();
            LOCALES
                .iter()
                .copied()
                .find(|c| c.eq_ignore_ascii_case(lang))
        })
        .unwrap_or("en")
}

/// One locale's messages.
pub struct Strings {
    code: &'static str,
    bundle: FluentBundle<FluentResource>,
}

impl Strings {
    /// The messages of `code`; a code the page does not speak gives English.
    pub fn new(code: &str) -> Self {
        let code = LOCALES.iter().copied().find(|c| *c == code).unwrap_or("en");
        let lang: LanguageIdentifier = code.parse().unwrap_or_default();
        let mut bundle = FluentBundle::new(vec![lang]);
        // Plain text in the page: no bidi isolation marks around placeables.
        bundle.set_use_isolating(false);
        // The catalogs are embedded and checked by `mise run i18n:check`; a parse error keeps
        // the messages that did parse.
        let res = match FluentResource::try_new(source(code).to_owned()) {
            Ok(r) => r,
            Err((r, _)) => r,
        };
        let _ = bundle.add_resource(res);
        Self { code, bundle }
    }

    /// The locale code in use.
    pub fn code(&self) -> &'static str {
        self.code
    }

    fn format(&self, t: Text, args: Option<&FluentArgs>) -> String {
        let Some(msg) = self.bundle.get_message(t.id()) else {
            return MISSING.to_owned();
        };
        let Some(pattern) = msg.value() else {
            return MISSING.to_owned();
        };
        let mut errors = Vec::new();
        self.bundle
            .format_pattern(pattern, args, &mut errors)
            .into_owned()
    }

    /// A text without placeholders.
    pub fn get(&self, t: Text) -> String {
        self.format(t, None)
    }

    /// A text with `$name`.
    pub fn name(&self, t: Text, name: &str) -> String {
        let mut args = FluentArgs::new();
        args.set("name", name.to_owned());
        self.format(t, Some(&args))
    }

    /// A text with `$n`, plural by the locale's rules.
    pub fn count(&self, t: Text, n: u32) -> String {
        let mut args = FluentArgs::new();
        args.set("n", n);
        self.format(t, Some(&args))
    }
}

thread_local! {
    static CURRENT: RefCell<Rc<Strings>> = RefCell::new(Rc::new(Strings::new("en")));
}

/// Speak `code` from now on (this thread; the page is single threaded).
pub fn set_locale(code: &str) {
    let s = Rc::new(Strings::new(code));
    CURRENT.with(|c| *c.borrow_mut() = s);
}

/// The locale code in use.
pub fn locale() -> &'static str {
    CURRENT.with(|c| c.borrow().code())
}

impl Text {
    /// The sentence in the current locale.
    pub fn get(self) -> String {
        CURRENT.with(|c| c.borrow().get(self))
    }

    /// The sentence with `$name` replaced by `name`.
    pub fn with_name(self, name: &str) -> String {
        CURRENT.with(|c| c.borrow().name(self, name))
    }

    /// The sentence with `$n` replaced by `n`.
    pub fn with_count(self, n: u32) -> String {
        CURRENT.with(|c| c.borrow().count(self, n))
    }
}
