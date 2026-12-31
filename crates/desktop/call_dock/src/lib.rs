//! The pipe between Parla and the Dock icon of a running call.
//!
//! On macOS a call has its own icon in the Dock. The Dock shows one icon per
//! app, so the icon belongs to a small helper app inside the bundle (this
//! crate's `parla_call` binary), which Parla starts when a call starts and ends
//! with it. The two talk over the helper's stdin and stdout, which only the
//! parent holds: there is no socket, port or URL another process could use.
//!
//! One line per message. Parla sends the whole Dock menu, already translated,
//! each time it changes; the helper sends a [`Command`] when the user acts.
//! When stdin closes (the call ended, Parla quit or crashed) the helper exits.

/// The name of the helper binary, in the bundle and in `target/`.
pub const HELPER_BINARY: &str = "parla_call";

/// The helper app, relative to `Parla.app/Contents`.
pub const HELPER_APP: &str = "Helpers/Parla Call.app";

const MENU: &str = "menu";

/// The labels of the icon's Dock menu, in its order.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Menu {
    /// "Mute", or "Unmute" while muted.
    pub mute: String,
    pub show: String,
    pub leave: String,
}

impl Menu {
    /// The line for the helper, without its newline.
    pub fn encode(&self) -> String {
        // A label may not break the line or its fields.
        let clean = |s: &str| s.replace(['\t', '\n', '\r'], " ");
        [
            MENU,
            &clean(&self.mute),
            &clean(&self.show),
            &clean(&self.leave),
        ]
        .join("\t")
    }

    /// The menu in a line from Parla; `None` for anything else.
    pub fn decode(line: &str) -> Option<Self> {
        let mut parts = line.split('\t');
        if parts.next() != Some(MENU) {
            return None;
        }
        let mut label = || parts.next().map(str::to_owned);
        let menu = Self {
            mute: label()?,
            show: label()?,
            leave: label()?,
        };
        parts.next().is_none().then_some(menu)
    }
}

/// What the user did on the icon.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Command {
    /// The icon was clicked or picked with Cmd+Tab, or Show call was chosen.
    Show,
    /// Mute or Unmute.
    ToggleMute,
    Leave,
    /// Quit: only the icon goes, the call stays.
    Hide,
}

impl Command {
    pub fn encode(self) -> &'static str {
        match self {
            Self::Show => "show",
            Self::ToggleMute => "mute",
            Self::Leave => "leave",
            Self::Hide => "hide",
        }
    }

    pub fn decode(line: &str) -> Option<Self> {
        [Self::Show, Self::ToggleMute, Self::Leave, Self::Hide]
            .into_iter()
            .find(|c| c.encode() == line)
    }
}
