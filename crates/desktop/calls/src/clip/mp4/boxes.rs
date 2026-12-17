//! Box builders: every function appends one complete box to a `Vec<u8>`.

/// Opens a box and returns its start; [`end`] patches the size.
pub(super) fn begin(out: &mut Vec<u8>, kind: &[u8; 4]) -> usize {
    let at = out.len();
    out.extend_from_slice(&[0; 4]);
    out.extend_from_slice(kind);
    at
}

/// Opens a full box (version and 24-bit flags).
pub(super) fn begin_full(out: &mut Vec<u8>, kind: &[u8; 4], version: u8, flags: u32) -> usize {
    let at = begin(out, kind);
    out.push(version);
    out.extend_from_slice(&flags.to_be_bytes()[1..]);
    at
}

/// Closes the box opened at `at`.
pub(super) fn end(out: &mut [u8], at: usize) {
    let size = u32::try_from(out.len() - at).unwrap_or(u32::MAX);
    out[at..at + 4].copy_from_slice(&size.to_be_bytes());
}

pub(super) fn u16be(out: &mut Vec<u8>, v: u16) {
    out.extend_from_slice(&v.to_be_bytes());
}

pub(super) fn u32be(out: &mut Vec<u8>, v: u32) {
    out.extend_from_slice(&v.to_be_bytes());
}

pub(super) fn u64be(out: &mut Vec<u8>, v: u64) {
    out.extend_from_slice(&v.to_be_bytes());
}

/// Movie timescale: milliseconds.
pub(super) const MOVIE_TIMESCALE: u32 = 1000;

/// File type box.
pub(super) fn ftyp() -> Vec<u8> {
    let mut out = Vec::with_capacity(32);
    let at = begin(&mut out, b"ftyp");
    out.extend_from_slice(b"isom");
    u32be(&mut out, 512);
    for brand in [b"isom", b"iso6", b"avc1", b"mp41"] {
        out.extend_from_slice(brand);
    }
    end(&mut out, at);
    out
}

/// `mdat` header with the 64-bit size form; the size is patched at finish.
pub(super) fn mdat_header(payload: u64) -> [u8; 16] {
    let mut h = [0u8; 16];
    h[0..4].copy_from_slice(&1u32.to_be_bytes());
    h[4..8].copy_from_slice(b"mdat");
    h[8..16].copy_from_slice(&(payload + 16).to_be_bytes());
    h
}

/// `avcC` from raw SPS and PPS NAL units (no start code).
pub(super) fn avcc(sps: &[u8], pps: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(16 + sps.len() + pps.len());
    let at = begin(&mut out, b"avcC");
    out.push(1);
    out.extend_from_slice(&[sps[1], sps[2], sps[3]]);
    out.push(0xFF);
    out.push(0xE1);
    u16be(&mut out, sps.len() as u16);
    out.extend_from_slice(sps);
    out.push(1);
    u16be(&mut out, pps.len() as u16);
    out.extend_from_slice(pps);
    end(&mut out, at);
    out
}

/// `stsd` with one `avc1` entry.
pub(super) fn stsd_video(width: u16, height: u16, avcc: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    let stsd = begin_full(&mut out, b"stsd", 0, 0);
    u32be(&mut out, 1);
    let e = begin(&mut out, b"avc1");
    out.extend_from_slice(&[0; 6]);
    u16be(&mut out, 1); // data reference index
    out.extend_from_slice(&[0; 16]); // pre_defined, reserved
    u16be(&mut out, width);
    u16be(&mut out, height);
    u32be(&mut out, 0x0048_0000); // 72 dpi
    u32be(&mut out, 0x0048_0000);
    u32be(&mut out, 0);
    u16be(&mut out, 1); // frame count
    out.extend_from_slice(&[0; 32]); // compressor name
    u16be(&mut out, 0x0018); // depth
    u16be(&mut out, 0xFFFF); // pre_defined
    out.extend_from_slice(avcc);
    end(&mut out, e);
    end(&mut out, stsd);
    out
}

/// `dOps` for mono 48 kHz, channel mapping family 0.
pub(super) fn dops(pre_skip: u16) -> Vec<u8> {
    let mut out = Vec::with_capacity(19);
    let at = begin(&mut out, b"dOps");
    out.push(0); // version
    out.push(1); // output channel count
    u16be(&mut out, pre_skip);
    u32be(&mut out, 48_000); // input sample rate
    u16be(&mut out, 0); // output gain
    out.push(0); // channel mapping family
    end(&mut out, at);
    out
}

/// `stsd` with one `Opus` entry.
pub(super) fn stsd_opus(pre_skip: u16) -> Vec<u8> {
    let mut out = Vec::new();
    let stsd = begin_full(&mut out, b"stsd", 0, 0);
    u32be(&mut out, 1);
    let e = begin(&mut out, b"Opus");
    out.extend_from_slice(&[0; 6]);
    u16be(&mut out, 1);
    out.extend_from_slice(&[0; 8]);
    u16be(&mut out, 1); // channel count
    u16be(&mut out, 16); // sample size
    u16be(&mut out, 0);
    u16be(&mut out, 0);
    u32be(&mut out, 48_000 << 16);
    out.extend_from_slice(&dops(pre_skip));
    end(&mut out, e);
    end(&mut out, stsd);
    out
}

/// `mvhd`: duration in [`MOVIE_TIMESCALE`] units.
pub(super) fn mvhd(duration: u32, next_track: u32) -> Vec<u8> {
    let mut out = Vec::with_capacity(108);
    let at = begin_full(&mut out, b"mvhd", 0, 0);
    u32be(&mut out, 0); // creation
    u32be(&mut out, 0); // modification
    u32be(&mut out, MOVIE_TIMESCALE);
    u32be(&mut out, duration);
    u32be(&mut out, 0x0001_0000); // rate 1.0
    u16be(&mut out, 0x0100); // volume 1.0
    out.extend_from_slice(&[0; 10]);
    matrix(&mut out);
    out.extend_from_slice(&[0; 24]);
    u32be(&mut out, next_track);
    end(&mut out, at);
    out
}

fn matrix(out: &mut Vec<u8>) {
    for v in [0x0001_0000u32, 0, 0, 0, 0x0001_0000, 0, 0, 0, 0x4000_0000] {
        u32be(out, v);
    }
}

/// `tkhd`: enabled, in the movie. `size` is width and height in pixels for a
/// video track; an audio track passes `None`.
pub(super) fn tkhd(id: u32, duration: u32, size: Option<(u16, u16)>) -> Vec<u8> {
    let mut out = Vec::with_capacity(92);
    let at = begin_full(&mut out, b"tkhd", 0, 3);
    u32be(&mut out, 0);
    u32be(&mut out, 0);
    u32be(&mut out, id);
    u32be(&mut out, 0);
    u32be(&mut out, duration);
    out.extend_from_slice(&[0; 8]);
    u16be(&mut out, 0); // layer
    u16be(&mut out, 0); // alternate group
    u16be(&mut out, if size.is_some() { 0 } else { 0x0100 });
    u16be(&mut out, 0);
    matrix(&mut out);
    let (w, h) = size.unwrap_or((0, 0));
    u32be(&mut out, u32::from(w) << 16);
    u32be(&mut out, u32::from(h) << 16);
    end(&mut out, at);
    out
}

/// `edts`/`elst` with the given `(segment_duration, media_time)` entries
/// (`media_time` -1 is an empty edit).
pub(super) fn edts(entries: &[(u32, i32)]) -> Vec<u8> {
    let mut out = Vec::new();
    let e = begin(&mut out, b"edts");
    let l = begin_full(&mut out, b"elst", 0, 0);
    u32be(&mut out, entries.len() as u32);
    for &(dur, time) in entries {
        u32be(&mut out, dur);
        out.extend_from_slice(&time.to_be_bytes());
        u16be(&mut out, 1); // media rate integer
        u16be(&mut out, 0); // fraction
    }
    end(&mut out, l);
    end(&mut out, e);
    out
}

/// `mdhd`.
pub(super) fn mdhd(timescale: u32, duration: u32) -> Vec<u8> {
    let mut out = Vec::with_capacity(32);
    let at = begin_full(&mut out, b"mdhd", 0, 0);
    u32be(&mut out, 0);
    u32be(&mut out, 0);
    u32be(&mut out, timescale);
    u32be(&mut out, duration);
    u16be(&mut out, 0x55C4); // "und"
    u16be(&mut out, 0);
    end(&mut out, at);
    out
}

/// `hdlr` for `vide` or `soun`.
pub(super) fn hdlr(kind: &[u8; 4], name: &str) -> Vec<u8> {
    let mut out = Vec::new();
    let at = begin_full(&mut out, b"hdlr", 0, 0);
    u32be(&mut out, 0);
    out.extend_from_slice(kind);
    out.extend_from_slice(&[0; 12]);
    out.extend_from_slice(name.as_bytes());
    out.push(0);
    end(&mut out, at);
    out
}

/// `vmhd` (video) or `smhd` (audio).
pub(super) fn media_header(video: bool) -> Vec<u8> {
    let mut out = Vec::new();
    if video {
        let at = begin_full(&mut out, b"vmhd", 0, 1);
        out.extend_from_slice(&[0; 8]);
        end(&mut out, at);
    } else {
        let at = begin_full(&mut out, b"smhd", 0, 0);
        out.extend_from_slice(&[0; 4]);
        end(&mut out, at);
    }
    out
}

/// `dinf` with a self-contained `url ` entry.
pub(super) fn dinf() -> Vec<u8> {
    let mut out = Vec::new();
    let d = begin(&mut out, b"dinf");
    let r = begin_full(&mut out, b"dref", 0, 0);
    u32be(&mut out, 1);
    let u = begin_full(&mut out, b"url ", 0, 1);
    end(&mut out, u);
    end(&mut out, r);
    end(&mut out, d);
    out
}
