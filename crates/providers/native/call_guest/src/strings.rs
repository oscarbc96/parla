//! Every sentence the page shows, in one place. English only for now; a
//! translation adds a function next to [`Text::en`].

macro_rules! texts {
    ($($k:ident => $en:expr,)*) => {
        /// A sentence of the page.
        #[derive(Clone, Copy, Debug, PartialEq, Eq)]
        pub enum Text { $($k,)* }

        impl Text {
            /// Every text, for tests and for filling the page.
            pub const ALL: &'static [Text] = &[$(Text::$k,)*];

            /// The English sentence.
            pub fn en(self) -> &'static str {
                match self { $(Text::$k => $en,)* }
            }
        }
    };
}

texts! {
    Title => "Join a call",
    Heading => "Join the call as a guest",
    NameLabel => "Your name",
    NameHint => "People in the call see this name, marked as a guest.",
    CheckDevices => "Check microphone and camera",
    DevicesOk => "Your microphone and camera work.",
    DevicesBlocked => "The browser did not allow the microphone or camera. You can still join and listen.",
    MicOn => "Microphone on",
    MicOff => "Microphone off",
    CameraOn => "Camera on",
    CameraOff => "Camera off",
    Join => "Join",
    Joining => "Joining…",
    Waiting => "Waiting for someone in the call to let you in…",
    Connecting => "Connecting…",
    InCall => "In the call",
    People => "People in the call",
    GuestSuffix => "(guest)",
    You => "You",
    Leave => "Leave",
    Denied => "Nobody let you in. You can close this page.",
    Removed => "You were removed from the call.",
    Ended => "The call has ended.",
    Left => "You left the call.",
    LinkInvalid => "This link does not work: it may have expired, been revoked or been used up.",
    Unavailable => "Guest links are not available on this server.",
    Failed => "The connection to the call was lost.",
    RateLimited => "Too many attempts. Wait a little and try again.",
    Network => "Could not reach the server. Try again.",
    NameEmpty => "Enter your name.",
    NameTooLong => "The name is at most 80 characters.",
    NameControl => "The name has characters that cannot be shown.",
    Unsupported => "This browser cannot join calls.",
    UseAnotherBrowser => "Use a current version of Chrome, Edge, Brave or Safari.",
    MissingWebCodecs => "It has no WebCodecs video encoder and decoder.",
    MissingAudioWorklet => "It has no audio worklets.",
    MissingWebAssembly => "It has no WebAssembly.",
    MissingMedia => "It cannot use a microphone or camera on this page.",
    MissingTrackProcessor => "It cannot read video frames from a camera (MediaStreamTrackProcessor).",
    MissingWebSocket => "It has no WebSocket.",
    Encrypted => "End-to-end encrypted",
    NotEncrypted => "Not end-to-end encrypted",
    Securing => "Securing call…",
    WaitingForKeys => "Waiting for keys",
    CantDecrypt => "Can't decrypt {name}'s audio and video",
    Someone => "someone",
    Retry => "Retry",
    Verify => "Verify",
    HideVerify => "Hide",
    VerifyIntro => "Read this code to the others in the call. Everyone in the call sees the same code; it changes when someone joins or leaves.",
    SafetyCode => "Safety code",
    CodesDiffer => "If someone sees a different code, the call may not be private: leave it.",
    Fingerprint => "Your key",
    FingerprintHint => "The person who let you in sees the same key next to your name.",
    NotSecured => "The call could not be secured end to end, so nothing was sent. You can close this page.",
    EncryptionUnsupported => "This call is encrypted in a way this page does not support.",
    Live => "Live",
    Watching => "{n} watching",
    OnStage => "On stage",
    RaiseHand => "Raise hand",
    LowerHand => "Lower hand",
    Reactions => "Reactions",
    YouAreOnStage => "You are on stage",
    BackInAudience => "You are back in the audience",
    Unmute => "Unmute",
    TurnOnCamera => "Turn on camera",
    Close => "Close",
    Questions => "Questions",
    AskLabel => "Ask a question",
    AskAnonymously => "Ask anonymously",
    Ask => "Ask",
    Anonymous => "Anonymous",
    Answered => "Answered",
    Dismissed => "Dismissed",
    Upvote => "Upvote",
    NoQuestions => "No questions yet.",
    QuestionEmpty => "Write a question.",
    QuestionTooLong => "A question is at most 500 characters.",
    QuestionControl => "The question has characters that cannot be sent.",
    QuestionTooSoon => "Wait a few seconds before asking again.",
}

impl Text {
    /// The English sentence with `{name}` replaced by `name`.
    pub fn with_name(self, name: &str) -> String {
        self.en().replace("{name}", name)
    }

    /// The English sentence with `{n}` replaced by `n`.
    pub fn with_count(self, n: u32) -> String {
        self.en().replace("{n}", &n.to_string())
    }
}
