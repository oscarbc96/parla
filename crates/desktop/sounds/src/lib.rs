//! The bundled sounds: notification sounds and call ringtones, compiled into
//! the binary (`assets/sounds`, CC0), plus the bar waveform the Settings
//! picker draws for each. GPUI-free; playing is the app's job.

use std::sync::OnceLock;

/// The setting value for "no sound".
pub const NONE: &str = "none";
/// The default sound for a message (`notifications.sound`).
pub const DEFAULT_NOTIFICATION: &str = "subtle";
/// The default sound for a call (`calls.ringtone`).
pub const DEFAULT_RINGTONE: &str = "parla-chime";

/// Bars in a waveform.
pub const WAVEFORM_BARS: usize = 22;
/// The tallest bar level (levels run `0..=MAX_LEVEL`).
pub const MAX_LEVEL: u8 = 6;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Notification,
    Ringtone,
}

#[derive(Debug)]
pub struct Sound {
    pub id: &'static str,
    pub kind: Kind,
    /// A 16 kHz mono 16-bit PCM WAV.
    pub bytes: &'static [u8],
    /// The Fluent key of the display name (`sound-name-<id>`).
    pub name_key: &'static str,
}

macro_rules! sound {
    ($id:literal, $kind:ident, $file:literal) => {
        Sound {
            id: $id,
            kind: Kind::$kind,
            bytes: include_bytes!(concat!("../../../../assets/sounds/", $file)),
            name_key: concat!("sound-name-", $id),
        }
    };
}

static NOTIFICATIONS: [Sound; 6] = [
    sound!("subtle", Notification, "notify-subtle.wav"),
    sound!("pop", Notification, "notify-pop.wav"),
    sound!("drop", Notification, "notify-drop.wav"),
    sound!("glass", Notification, "notify-glass.wav"),
    sound!("duet", Notification, "notify-duet.wav"),
    sound!("spark", Notification, "notify-spark.wav"),
];

static RINGTONES: [Sound; 4] = [
    sound!("parla-chime", Ringtone, "parla-chime.wav"),
    sound!("marimba", Ringtone, "ring-marimba.wav"),
    sound!("pulse", Ringtone, "ring-pulse.wav"),
    sound!("carillon", Ringtone, "ring-carillon.wav"),
];

pub fn notification_sounds() -> &'static [Sound] {
    &NOTIFICATIONS
}

pub fn ringtones() -> &'static [Sound] {
    &RINGTONES
}

/// The sound with this id (`none` and unknown ids give `None`).
pub fn find(id: &str) -> Option<&'static Sound> {
    NOTIFICATIONS
        .iter()
        .chain(RINGTONES.iter())
        .find(|s| s.id == id)
}

const COUNT: usize = NOTIFICATIONS.len() + RINGTONES.len();

type Waveform = [u8; WAVEFORM_BARS];

/// One slot per catalogue sound, filled on first use.
static WAVEFORMS: [OnceLock<Waveform>; COUNT] = [const { OnceLock::new() }; COUNT];

/// The bar levels (`0..=6`) of a sound: the peak of each of 22 equal slices,
/// scaled to the sound's own peak, at least 1 for an audible slice. Computed
/// once per sound.
pub fn waveform(id: &str) -> Option<&'static Waveform> {
    let index = NOTIFICATIONS
        .iter()
        .chain(RINGTONES.iter())
        .position(|s| s.id == id)?;
    let sound = find(id)?;
    Some(WAVEFORMS[index].get_or_init(|| compute(sound.bytes)))
}

fn compute(wav: &[u8]) -> Waveform {
    let samples = pcm(wav);
    let mut peaks = [0u32; WAVEFORM_BARS];
    let len = samples.len();
    for (i, s) in samples.iter().enumerate() {
        let bar = i * WAVEFORM_BARS / len;
        peaks[bar] = peaks[bar].max(u32::from(s.unsigned_abs()));
    }
    let top = peaks.iter().copied().max().unwrap_or(0);
    let mut out = [0u8; WAVEFORM_BARS];
    if top == 0 {
        return out;
    }
    for (o, p) in out.iter_mut().zip(peaks) {
        if p == 0 {
            continue;
        }
        let level = (p * u32::from(MAX_LEVEL) + top / 2) / top;
        *o = (level as u8).clamp(1, MAX_LEVEL);
    }
    out
}

/// The `data` chunk of a 16-bit WAV as samples; empty when malformed.
fn pcm(wav: &[u8]) -> Vec<i16> {
    let mut at = 12;
    while at + 8 <= wav.len() {
        let len = u32::from_le_bytes([wav[at + 4], wav[at + 5], wav[at + 6], wav[at + 7]]) as usize;
        let end = (at + 8 + len).min(wav.len());
        if &wav[at..at + 4] == b"data" {
            return wav[at + 8..end]
                .as_chunks::<2>()
                .0
                .iter()
                .map(|c| i16::from_le_bytes(*c))
                .collect();
        }
        at += 8 + len + (len & 1);
    }
    Vec::new()
}
