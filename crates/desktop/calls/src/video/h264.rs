//! H.264 bitstream helpers: Annex B and AVCC framing.
//!
//! The WebRTC peer hands over and takes whole frames as Annex B (NAL units
//! separated by `00 00 01` or `00 00 00 01` start codes), with SPS and PPS
//! in-band before every keyframe. VideoToolbox uses AVCC (a 4-byte
//! big-endian length before each NAL). Everything here is pure Rust.

use super::VideoError;

/// Sequence parameter set.
pub const NAL_SPS: u8 = 7;
/// Picture parameter set.
pub const NAL_PPS: u8 = 8;
/// Coded slice of an IDR picture (a keyframe).
pub const NAL_IDR: u8 = 5;
/// Coded slice of a non-IDR picture.
pub const NAL_NON_IDR: u8 = 1;
/// Supplemental enhancement information.
pub const NAL_SEI: u8 = 6;
/// Access unit delimiter.
pub const NAL_AUD: u8 = 9;

/// The NAL units of an Annex B byte stream, without their start codes.
///
/// Handles three- and four-byte start codes, ignores leading and trailing
/// zero padding, and yields nothing for empty input.
pub fn nal_units(annexb: &[u8]) -> impl Iterator<Item = &[u8]> {
    NalUnits {
        data: annexb,
        pos: 0,
        current: None,
        raw: false,
        done: false,
    }
}

/// Finds the next three-byte start code (`00 00 01`), returning its start
/// and the first byte after it.
fn next_start_code(data: &[u8], from: usize) -> Option<(usize, usize)> {
    let mut i = from;
    while i + 2 < data.len() {
        if data[i] == 0 && data[i + 1] == 0 && data[i + 2] == 1 {
            return Some((i, i + 3));
        }
        i += 1;
    }
    None
}

fn trim_trailing_zeros(data: &[u8], start: usize, mut end: usize) -> usize {
    while end > start && data[end - 1] == 0 {
        end -= 1;
    }
    end
}

struct NalUnits<'a> {
    data: &'a [u8],
    pos: usize,
    current: Option<usize>,
    raw: bool,
    done: bool,
}

impl<'a> Iterator for NalUnits<'a> {
    type Item = &'a [u8];

    fn next(&mut self) -> Option<Self::Item> {
        if self.done {
            return None;
        }
        loop {
            let Some(start) = self.current else {
                match next_start_code(self.data, self.pos) {
                    Some((_, body)) => {
                        self.current = Some(body);
                        self.pos = body;
                        continue;
                    }
                    None => {
                        // A frame without a start code is one NAL; anything
                        // already yielded means the stream ended.
                        self.done = true;
                        if !self.raw && self.pos == 0 && !self.data.is_empty() {
                            let end = trim_trailing_zeros(self.data, 0, self.data.len());
                            if end > 0 {
                                self.raw = true;
                                return Some(&self.data[..end]);
                            }
                        }
                        return None;
                    }
                }
            };
            match next_start_code(self.data, self.pos) {
                Some((code, _)) => {
                    let end = trim_trailing_zeros(self.data, start, code);
                    self.current = None;
                    self.pos = code;
                    if end > start {
                        return Some(&self.data[start..end]);
                    }
                }
                None => {
                    let end = trim_trailing_zeros(self.data, start, self.data.len());
                    self.done = true;
                    if end > start {
                        return Some(&self.data[start..end]);
                    }
                    return None;
                }
            }
        }
    }
}

/// The type of a NAL unit: the low five bits of its first byte.
pub fn nal_type(nal: &[u8]) -> u8 {
    nal.first().map_or(0, |byte| byte & 0x1f)
}

/// Whether the frame carries an IDR (key) picture.
pub fn is_keyframe(annexb: &[u8]) -> bool {
    nal_units(annexb).any(|nal| nal_type(nal) == NAL_IDR)
}

/// The first SPS and first PPS of the frame, without start codes, each when
/// the frame carries it (a keyframe may carry only one of them).
pub fn parameter_sets_each(annexb: &[u8]) -> (Option<Vec<u8>>, Option<Vec<u8>>) {
    let mut sps = None;
    let mut pps = None;
    for nal in nal_units(annexb) {
        match nal_type(nal) {
            NAL_SPS if sps.is_none() => sps = Some(nal.to_vec()),
            NAL_PPS if pps.is_none() => pps = Some(nal.to_vec()),
            _ => {}
        }
        if sps.is_some() && pps.is_some() {
            break;
        }
    }
    (sps, pps)
}

/// The first SPS and first PPS of the frame, without start codes.
pub fn parameter_sets(annexb: &[u8]) -> Option<(Vec<u8>, Vec<u8>)> {
    let (sps, pps) = parameter_sets_each(annexb);
    Some((sps?, pps?))
}

/// Makes a keyframe carry both parameter sets: whichever of the SPS and PPS
/// the frame lacks is taken from `sps` and `pps` (NAL units without start
/// codes) and placed first. A frame that has both comes back unchanged.
pub fn ensure_parameter_sets(annexb: &[u8], sps: &[u8], pps: &[u8]) -> Vec<u8> {
    let (own_sps, own_pps) = parameter_sets_each(annexb);
    if own_sps.is_some() && own_pps.is_some() {
        return annexb.to_vec();
    }
    const START: [u8; 4] = [0, 0, 0, 1];
    let mut out = Vec::with_capacity(annexb.len() + sps.len() + pps.len() + 8);
    for nal in [
        own_sps.as_deref().unwrap_or(sps),
        own_pps.as_deref().unwrap_or(pps),
    ] {
        out.extend_from_slice(&START);
        out.extend_from_slice(nal);
    }
    for nal in nal_units(annexb) {
        if !matches!(nal_type(nal), NAL_SPS | NAL_PPS) {
            out.extend_from_slice(&START);
            out.extend_from_slice(nal);
        }
    }
    out
}

/// Converts Annex B to AVCC: every NAL prefixed by its length as a four-byte
/// big-endian integer. With `skip_parameter_sets`, SPS, PPS and AUD are left
/// out (VideoToolbox takes them from the format description).
pub fn to_avcc(annexb: &[u8], skip_parameter_sets: bool) -> Vec<u8> {
    let mut out = Vec::with_capacity(annexb.len());
    for nal in nal_units(annexb) {
        let kind = nal_type(nal);
        if skip_parameter_sets && matches!(kind, NAL_SPS | NAL_PPS | NAL_AUD) {
            continue;
        }
        let Ok(len) = u32::try_from(nal.len()) else {
            continue;
        };
        out.extend_from_slice(&len.to_be_bytes());
        out.extend_from_slice(nal);
    }
    out
}

/// Converts AVCC to Annex B, appending to `out`. A length running past the
/// end is an error, never a panic.
pub fn avcc_to_annexb(avcc: &[u8], out: &mut Vec<u8>) -> Result<(), VideoError> {
    let mut pos = 0usize;
    while pos < avcc.len() {
        let Some(header) = avcc.get(pos..pos + 4) else {
            return Err(VideoError::Codec("AVCC ends inside a NAL length".into()));
        };
        let len = u32::from_be_bytes([header[0], header[1], header[2], header[3]]) as usize;
        pos += 4;
        if len == 0 {
            return Err(VideoError::Codec("AVCC NAL has zero length".into()));
        }
        let Some(nal) = avcc.get(pos..pos + len) else {
            return Err(VideoError::Codec(format!(
                "AVCC NAL of {len} bytes runs past the end"
            )));
        };
        out.extend_from_slice(&[0, 0, 0, 1]);
        out.extend_from_slice(nal);
        pos += len;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// An Annex B frame with an SPS, a PPS and a picture, the same shape the
    /// encoder emits.
    fn frame(picture_type: u8) -> Vec<u8> {
        let mut out = Vec::new();
        for (nal, three_byte) in [
            (&[NAL_SPS, 0x42, 0x00, 0x1f][..], false),
            (&[NAL_PPS, 0xce, 0x3c, 0x80][..], true),
            (&[picture_type, 0x88, 0x84, 0x00, 0x33][..], false),
        ] {
            out.extend_from_slice(if three_byte {
                &[0, 0, 1]
            } else {
                &[0, 0, 0, 1]
            });
            out.extend_from_slice(nal);
        }
        out
    }

    #[test]
    fn ensure_parameter_sets_prepends_missing_sets_before_a_keyframe() {
        let sps = vec![NAL_SPS, 0x42, 0x00, 0x1f];
        let pps = vec![NAL_PPS, 0xce, 0x3c, 0x80];
        let idr = [0, 0, 0, 1, NAL_IDR, 1, 2, 3];
        let out = ensure_parameter_sets(&idr, &sps, &pps);
        let kinds: Vec<u8> = nal_units(&out).map(nal_type).collect();
        assert_eq!(kinds, [NAL_SPS, NAL_PPS, NAL_IDR]);
        assert_eq!(parameter_sets(&out), Some((sps.clone(), pps.clone())));
        // A frame that already has both is returned untouched.
        let full = frame(NAL_IDR);
        assert_eq!(ensure_parameter_sets(&full, &sps, &pps), full);
        // A lone SPS gains the cached PPS, with the frame's own SPS kept first.
        let own_sps = [0, 0, 0, 1, NAL_SPS, 9, 9, 9];
        let mut lone = own_sps.to_vec();
        lone.extend_from_slice(&idr);
        let out = ensure_parameter_sets(&lone, &sps, &pps);
        let kinds: Vec<u8> = nal_units(&out).map(nal_type).collect();
        assert_eq!(kinds, [NAL_SPS, NAL_PPS, NAL_IDR]);
        assert_eq!(parameter_sets_each(&out).0, Some(vec![NAL_SPS, 9, 9, 9]));
    }

    #[test]
    fn nal_units_handles_both_start_codes_and_empty_input() {
        assert_eq!(nal_units(&[]).count(), 0);
        let f = frame(NAL_IDR);
        let units: Vec<&[u8]> = nal_units(&f).collect();
        assert_eq!(units.len(), 3);
        assert_eq!(nal_type(units[0]), NAL_SPS);
        assert_eq!(nal_type(units[1]), NAL_PPS);
        assert_eq!(nal_type(units[2]), NAL_IDR);
        // A frame without a leading start code starts at the first byte.
        let raw = [0x65u8, 1, 2, 3];
        assert_eq!(nal_units(&raw).collect::<Vec<_>>(), vec![&raw[..]]);
        // Trailing zero padding is not part of the last NAL.
        let mut padded = f.clone();
        padded.extend_from_slice(&[0, 0]);
        let units: Vec<&[u8]> = nal_units(&padded).collect();
        assert_eq!(units.len(), 3);
        assert_eq!(units[2].last(), Some(&0x33));
    }

    #[test]
    fn nal_type_reads_the_low_five_bits() {
        assert_eq!(nal_type(&[0x67]), NAL_SPS);
        assert_eq!(nal_type(&[0x68]), NAL_PPS);
        assert_eq!(nal_type(&[0x65]), NAL_IDR);
        assert_eq!(nal_type(&[0x41]), NAL_NON_IDR);
        assert_eq!(nal_type(&[0x06]), NAL_SEI);
        assert_eq!(nal_type(&[0x09]), NAL_AUD);
        assert_eq!(nal_type(&[]), 0);
    }

    #[test]
    fn keyframes_are_the_ones_with_an_idr() {
        assert!(is_keyframe(&frame(NAL_IDR)));
        assert!(!is_keyframe(&frame(NAL_NON_IDR)));
        assert!(!is_keyframe(&[]));
        assert!(!is_keyframe(&[0, 0, 1, NAL_SPS, 1]));
    }

    #[test]
    fn parameter_sets_finds_the_first_sps_and_pps() {
        let f = frame(NAL_IDR);
        let (sps, pps) = parameter_sets(&f).expect("both sets");
        assert_eq!(sps, [NAL_SPS, 0x42, 0x00, 0x1f]);
        assert_eq!(pps, [NAL_PPS, 0xce, 0x3c, 0x80]);
        let delta_only = [0, 0, 0, 1, NAL_NON_IDR, 1, 2];
        assert_eq!(parameter_sets(&delta_only), None);
        assert_eq!(parameter_sets(&[]), None);
    }

    #[test]
    fn avcc_round_trips_and_can_drop_parameter_sets() {
        let f = frame(NAL_IDR);
        let avcc = to_avcc(&f, false);
        let mut back = Vec::new();
        avcc_to_annexb(&avcc, &mut back).unwrap();
        let (before, after): (Vec<_>, Vec<_>) =
            (nal_units(&f).collect(), nal_units(&back).collect());
        assert_eq!(before, after);

        let stripped = to_avcc(&f, true);
        let mut stripped_annexb = Vec::new();
        avcc_to_annexb(&stripped, &mut stripped_annexb).unwrap();
        let units: Vec<&[u8]> = nal_units(&stripped_annexb).collect();
        assert_eq!(units.len(), 1, "only the picture NAL survives");
        assert_eq!(nal_type(units[0]), NAL_IDR);
    }

    #[test]
    fn avcc_to_annexb_rejects_a_length_past_the_end() {
        let mut out = Vec::new();
        assert!(avcc_to_annexb(&[0, 0, 0, 9, 1, 2], &mut out).is_err());
        assert!(avcc_to_annexb(&[0, 0], &mut out).is_err());
        // A zero-length NAL is not a NAL: it is rejected, not appended.
        assert!(avcc_to_annexb(&[0, 0, 0, 0], &mut out).is_err());
    }

    /// A tiny deterministic generator: no dependency on `rand`, and the same
    /// bytes on every machine.
    struct Lcg(u64);

    impl Lcg {
        fn next(&mut self) -> u8 {
            self.0 = self.0.wrapping_mul(6364136223846793005).wrapping_add(1);
            (self.0 >> 33) as u8
        }
    }

    #[test]
    fn random_bytes_never_panic() {
        let mut rng = Lcg(7);
        for len in 0..200 {
            let mut bytes = Vec::with_capacity(len);
            for _ in 0..len {
                bytes.push(rng.next());
            }
            let _ = nal_units(&bytes).count();
            let _ = is_keyframe(&bytes);
            let _ = parameter_sets(&bytes);
            let avcc = to_avcc(&bytes, true);
            let mut out = Vec::new();
            let _ = avcc_to_annexb(&avcc, &mut out);
            // AVCC that the generator never produced, lengths and all.
            let mut raw = bytes.clone();
            raw.extend_from_slice(&[0xff, 0xff, 0xff, 0xff]);
            let _ = avcc_to_annexb(&raw, &mut out);
        }
    }
}
