use std::collections::HashSet;

use sounds::{
    DEFAULT_NOTIFICATION, DEFAULT_RINGTONE, Kind, NONE, find, notification_sounds, ringtones,
    waveform,
};

fn all() -> Vec<&'static sounds::Sound> {
    notification_sounds().iter().chain(ringtones()).collect()
}

/// The PCM samples of a 16-bit mono WAV, parsed by hand.
fn pcm(bytes: &[u8]) -> Vec<i16> {
    assert_eq!(&bytes[0..4], b"RIFF");
    assert_eq!(&bytes[8..12], b"WAVE");
    let mut at = 12;
    let (mut fmt_ok, mut data) = (false, None);
    while at + 8 <= bytes.len() {
        let id = &bytes[at..at + 4];
        let len = u32::from_le_bytes(bytes[at + 4..at + 8].try_into().unwrap()) as usize;
        let body = &bytes[at + 8..at + 8 + len];
        if id == b"fmt " {
            assert_eq!(u16::from_le_bytes([body[0], body[1]]), 1, "PCM");
            assert_eq!(u16::from_le_bytes([body[2], body[3]]), 1, "mono");
            assert_eq!(u16::from_le_bytes([body[14], body[15]]), 16, "16-bit");
            fmt_ok = true;
        } else if id == b"data" {
            data = Some(body);
        }
        at += 8 + len + (len & 1);
    }
    assert!(fmt_ok);
    data.unwrap()
        .as_chunks::<2>()
        .0
        .iter()
        .map(|c| i16::from_le_bytes(*c))
        .collect()
}

#[test]
fn every_sound_is_16_bit_mono_pcm() {
    for s in all() {
        assert!(!pcm(s.bytes).is_empty(), "{}", s.id);
    }
}

#[test]
fn catalogue_sizes_and_kinds() {
    assert_eq!(notification_sounds().len(), 6);
    assert_eq!(ringtones().len(), 4);
    assert!(
        notification_sounds()
            .iter()
            .all(|s| s.kind == Kind::Notification)
    );
    assert!(ringtones().iter().all(|s| s.kind == Kind::Ringtone));
}

#[test]
fn ids_are_unique_and_have_name_keys() {
    let ids: HashSet<_> = all().iter().map(|s| s.id).collect();
    assert_eq!(ids.len(), all().len());
    assert!(!ids.contains(NONE));
    for s in all() {
        assert_eq!(s.name_key, format!("sound-name-{}", s.id));
    }
}

#[test]
fn find_and_defaults() {
    assert_eq!(find("glass").unwrap().id, "glass");
    assert_eq!(find("marimba").unwrap().kind, Kind::Ringtone);
    assert!(find("nope").is_none());
    assert!(find(NONE).is_none());
    assert_eq!(find(DEFAULT_NOTIFICATION).unwrap().kind, Kind::Notification);
    assert_eq!(find(DEFAULT_RINGTONE).unwrap().kind, Kind::Ringtone);
}

#[test]
fn waveform_is_not_flat_and_in_range() {
    for s in all() {
        let w = waveform(s.id).unwrap();
        assert!(w.iter().all(|&l| l <= 6), "{}", s.id);
        assert_eq!(*w.iter().max().unwrap(), 6, "{} peaks at 6", s.id);
        assert!(w.iter().min() != w.iter().max(), "{} is flat", s.id);
    }
}

#[test]
fn short_sounds_start_loud() {
    for s in notification_sounds() {
        let w = waveform(s.id).unwrap();
        assert!(w[..4].iter().any(|&l| l >= 4), "{} {:?}", s.id, w);
    }
}

#[test]
fn unknown_waveform_is_none() {
    assert!(waveform("nope").is_none());
    assert!(waveform(NONE).is_none());
}

#[test]
fn waveform_is_computed_once() {
    assert!(std::ptr::eq(
        waveform("pop").unwrap(),
        waveform("pop").unwrap()
    ));
}
