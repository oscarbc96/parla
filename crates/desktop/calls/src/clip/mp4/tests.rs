use std::io::Cursor;

use super::boxes;
use super::*;

/// Baseline SPS (profile 66, compat 0xC0, level 30) and a PPS, no start code.
const SPS: [u8; 8] = [0x67, 0x42, 0xC0, 0x1E, 0xDA, 0x05, 0x82, 0x59];
const PPS: [u8; 4] = [0x68, 0xCE, 0x3C, 0x80];

fn key_frame(tag: u8) -> Vec<u8> {
    let mut v = vec![0, 0, 0, 1];
    v.extend_from_slice(&SPS);
    v.extend_from_slice(&[0, 0, 0, 1]);
    v.extend_from_slice(&PPS);
    v.extend_from_slice(&[0, 0, 0, 1, 0x65, tag, tag, tag]);
    v
}

fn delta_frame(tag: u8) -> Vec<u8> {
    let mut v = vec![0, 0, 0, 1, 0x41, tag, tag];
    v.extend_from_slice(&[tag; 3]);
    v
}

/// Minimal box walker: `(kind, payload range)` of each box in `buf[range]`.
fn walk(buf: &[u8], range: std::ops::Range<usize>) -> Vec<([u8; 4], std::ops::Range<usize>)> {
    let mut out = Vec::new();
    let mut pos = range.start;
    while pos < range.end {
        let mut size = u32::from_be_bytes(buf[pos..pos + 4].try_into().unwrap()) as usize;
        let kind: [u8; 4] = buf[pos + 4..pos + 8].try_into().unwrap();
        let mut head = 8;
        if size == 1 {
            size = u64::from_be_bytes(buf[pos + 8..pos + 16].try_into().unwrap()) as usize;
            head = 16;
        }
        assert!(size >= head && pos + size <= range.end, "box {kind:?} size");
        out.push((kind, pos + head..pos + size));
        pos += size;
    }
    assert_eq!(pos, range.end, "boxes tile their parent");
    out
}

fn find(
    buf: &[u8],
    range: std::ops::Range<usize>,
    kind: &[u8; 4],
) -> Option<std::ops::Range<usize>> {
    walk(buf, range)
        .into_iter()
        .find(|b| &b.0 == kind)
        .map(|b| b.1)
}

fn path(buf: &[u8], kinds: &[&[u8; 4]]) -> Option<std::ops::Range<usize>> {
    let mut r = 0..buf.len();
    for k in kinds {
        r = find(buf, r, k)?;
    }
    Some(r)
}

/// `moov` is the last box; with a faked `mdat` size the top level cannot be
/// walked, so cut the file at the last `moov` tag.
fn tail_moov(buf: &[u8]) -> &[u8] {
    let at = buf.windows(4).rposition(|w| w == b"moov").unwrap();
    &buf[at - 4..]
}

fn traks(buf: &[u8]) -> Vec<std::ops::Range<usize>> {
    let moov = path(buf, &[b"moov"]).unwrap();
    walk(buf, moov)
        .into_iter()
        .filter(|b| &b.0 == b"trak")
        .map(|b| b.1)
        .collect()
}

fn stbl_box(
    buf: &[u8],
    trak: &std::ops::Range<usize>,
    kind: &[u8; 4],
) -> Option<std::ops::Range<usize>> {
    let mdia = find(buf, trak.clone(), b"mdia")?;
    let minf = find(buf, mdia, b"minf")?;
    let stbl = find(buf, minf, b"stbl")?;
    find(buf, stbl, kind)
}

fn be32(buf: &[u8], at: usize) -> u32 {
    u32::from_be_bytes(buf[at..at + 4].try_into().unwrap())
}

/// Write and Seek that keep nothing: the bounded-memory test only looks at
/// the muxer's own tables.
#[derive(Default)]
struct SinkSeek(u64);

impl Write for SinkSeek {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.0 += buf.len() as u64;
        Ok(buf.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

impl Seek for SinkSeek {
    fn seek(&mut self, _: SeekFrom) -> io::Result<u64> {
        Ok(self.0)
    }
}

fn writer() -> Mp4Writer<Cursor<Vec<u8>>> {
    Mp4Writer::new(
        Cursor::new(Vec::new()),
        Some(VideoTrack {
            width: 640,
            height: 360,
        }),
        OpusTrack { pre_skip: 312 },
    )
    .unwrap()
}

fn stts(buf: &[u8], trak: &std::ops::Range<usize>) -> Vec<(u32, u32)> {
    let r = stbl_box(buf, trak, b"stts").unwrap();
    let n = be32(buf, r.start + 4) as usize;
    (0..n)
        .map(|i| {
            (
                be32(buf, r.start + 8 + i * 8),
                be32(buf, r.start + 12 + i * 8),
            )
        })
        .collect()
}

fn stsc(buf: &[u8], trak: &std::ops::Range<usize>) -> Vec<(u32, u32)> {
    let r = stbl_box(buf, trak, b"stsc").unwrap();
    let n = be32(buf, r.start + 4) as usize;
    (0..n)
        .map(|i| {
            (
                be32(buf, r.start + 8 + i * 12),
                be32(buf, r.start + 12 + i * 12),
            )
        })
        .collect()
}

fn stsz(buf: &[u8], trak: &std::ops::Range<usize>) -> Vec<u32> {
    let r = stbl_box(buf, trak, b"stsz").unwrap();
    let n = be32(buf, r.start + 8) as usize;
    (0..n).map(|i| be32(buf, r.start + 12 + i * 4)).collect()
}

fn offsets(buf: &[u8], trak: &std::ops::Range<usize>) -> Vec<u64> {
    if let Some(r) = stbl_box(buf, trak, b"stco") {
        let n = be32(buf, r.start + 4) as usize;
        (0..n)
            .map(|i| u64::from(be32(buf, r.start + 8 + i * 4)))
            .collect()
    } else {
        let r = stbl_box(buf, trak, b"co64").unwrap();
        let n = be32(buf, r.start + 4) as usize;
        (0..n)
            .map(|i| {
                u64::from_be_bytes(
                    buf[r.start + 8 + i * 8..r.start + 16 + i * 8]
                        .try_into()
                        .unwrap(),
                )
            })
            .collect()
    }
}

#[test]
fn ftyp_golden() {
    let mut want = Vec::new();
    want.extend_from_slice(&[0, 0, 0, 32]);
    want.extend_from_slice(b"ftypisom");
    want.extend_from_slice(&[0, 0, 2, 0]);
    want.extend_from_slice(b"isomiso6avc1mp41");
    assert_eq!(boxes::ftyp(), want);
}

#[test]
fn avcc_golden() {
    let got = boxes::avcc(&SPS, &PPS);
    let mut want = vec![0, 0, 0, 31, b'a', b'v', b'c', b'C'];
    want.extend_from_slice(&[1, 0x42, 0xC0, 0x1E, 0xFF, 0xE1, 0, 8]);
    want.extend_from_slice(&SPS);
    want.extend_from_slice(&[1, 0, 4]);
    want.extend_from_slice(&PPS);
    assert_eq!(got, want);
}

#[test]
fn dops_golden() {
    let want: Vec<u8> = vec![
        0, 0, 0, 19, b'd', b'O', b'p', b's', 0, 1, 0x01, 0x38, 0, 0, 0xBB, 0x80, 0, 0, 0,
    ];
    assert_eq!(boxes::dops(312), want);
}

#[test]
fn elst_golden() {
    let got = boxes::edts(&[(2000, 312)]);
    let mut want = vec![0, 0, 0, 36, b'e', b'd', b't', b's'];
    want.extend_from_slice(&[0, 0, 0, 28, b'e', b'l', b's', b't', 0, 0, 0, 0, 0, 0, 0, 1]);
    want.extend_from_slice(&[0, 0, 0x07, 0xD0, 0, 0, 0x01, 0x38, 0, 1, 0, 0]);
    assert_eq!(got, want);
}

#[test]
fn audio_elst_media_time_is_pre_skip() {
    let mut w = writer();
    w.video(&key_frame(1), 0, true).unwrap();
    for _ in 0..50 {
        w.audio(&[1, 2, 3], 960).unwrap();
    }
    let buf = w.finish().unwrap().into_inner();
    let t = traks(&buf);
    let audio = &t[1];
    let edts = find(&buf, audio.clone(), b"edts").unwrap();
    let elst = find(&buf, edts, b"elst").unwrap();
    assert_eq!(be32(&buf, elst.start + 4), 1);
    // 50 * 960 = 48000 samples, minus 312 pre-skip.
    assert_eq!(be32(&buf, elst.start + 8), (48_000 - 312) * 1000 / 48_000);
    assert_eq!(be32(&buf, elst.start + 12), 312);
}

#[test]
fn stts_run_length_constant_and_variable() {
    let mut w = writer();
    for i in 0..10u64 {
        w.video(&key_frame(1), i * 3000, i == 0).unwrap();
    }
    for pts in [30_000u64, 33_000, 39_000, 42_000] {
        w.video(&delta_frame(2), pts, false).unwrap();
    }
    w.audio(&[9], 960).unwrap();
    let buf = w.finish().unwrap().into_inner();
    let t = traks(&buf);
    // 10 samples at 3000 (the tenth lasts until 30000), then 3000, 6000, 3000
    // and the last reuses 3000.
    assert_eq!(stts(&buf, &t[0]), vec![(11, 3000), (1, 6000), (2, 3000)]);
    assert_eq!(stsz(&buf, &t[0]).len(), 14);
    assert_eq!(stts(&buf, &t[1]), vec![(1, 960)]);
}

#[test]
fn stsc_runs_across_track_switches_and_stss() {
    let mut w = writer();
    w.video(&delta_frame(0), 0, false).unwrap(); // dropped: before a keyframe
    w.video(&key_frame(1), 0, true).unwrap();
    w.video(&delta_frame(2), 3000, false).unwrap();
    w.audio(&[1], 960).unwrap(); // switch: chunk 1 (v:2) closes
    w.audio(&[2], 960).unwrap();
    w.audio(&[3], 960).unwrap();
    w.video(&delta_frame(3), 6000, false).unwrap(); // chunk 2 (a:3) closes
    w.video(&key_frame(4), 9000, true).unwrap();
    w.audio(&[4], 960).unwrap(); // chunk 3 (v:2) closes
    let buf = w.finish().unwrap().into_inner();
    let t = traks(&buf);
    // Video chunks: [2], [2] -> one run. Audio chunks: [3], [1].
    assert_eq!(stsc(&buf, &t[0]), vec![(1, 2)]);
    assert_eq!(stsc(&buf, &t[1]), vec![(1, 3), (2, 1)]);
    assert_eq!(offsets(&buf, &t[0]).len(), 2);
    assert_eq!(offsets(&buf, &t[1]).len(), 2);
    let r = stbl_box(&buf, &t[0], b"stss").unwrap();
    assert_eq!(be32(&buf, r.start + 4), 2);
    assert_eq!(be32(&buf, r.start + 8), 1);
    assert_eq!(be32(&buf, r.start + 12), 4);
    assert!(stbl_box(&buf, &t[1], b"stss").is_none());
}

#[test]
fn chunks_cut_after_500_ms() {
    let mut w = writer();
    for i in 0..30u64 {
        w.video(&key_frame(1), i * 3000, i == 0).unwrap();
    }
    let buf = w.finish().unwrap().into_inner();
    let t = traks(&buf);
    // 3000 ticks apart: the sample at 45000 ticks opens the next chunk, so
    // two chunks of 15 samples: one run.
    assert_eq!(stsc(&buf, &t[0]), vec![(1, 15)]);
    assert_eq!(offsets(&buf, &t[0]).len(), 2);
}

#[test]
fn co64_when_an_offset_exceeds_32_bits() {
    let mut w = writer();
    w.pos = u64::from(u32::MAX) + 100;
    w.video(&key_frame(1), 0, true).unwrap();
    w.audio(&[1, 2, 3], 960).unwrap();
    let buf = w.finish().unwrap().into_inner();
    let buf = tail_moov(&buf);
    let t = traks(buf);
    assert!(stbl_box(buf, &t[0], b"co64").is_some());
    assert!(stbl_box(buf, &t[0], b"stco").is_none());
    assert_eq!(offsets(buf, &t[0])[0], u64::from(u32::MAX) + 100);
}

#[test]
fn parse_back_sizes_counts_and_avcc_prefixes() {
    let mut w = writer();
    for i in 0..40u64 {
        w.video(&key_frame(i as u8 + 1), i * 3750, i % 10 == 0)
            .unwrap();
        w.audio(&[7; 20], 960).unwrap();
    }
    let buf = w.finish().unwrap().into_inner();
    // Top level: ftyp, mdat, moov tile the file.
    let top: Vec<_> = walk(&buf, 0..buf.len()).into_iter().map(|b| b.0).collect();
    assert_eq!(top, vec![*b"ftyp", *b"mdat", *b"moov"]);
    let t = traks(&buf);
    let sizes = stsz(&buf, &t[0]);
    assert_eq!(sizes.len(), 40);
    assert_eq!(stts(&buf, &t[0]).iter().map(|r| r.0).sum::<u32>(), 40);
    assert_eq!(stsz(&buf, &t[1]).len(), 40);
    // Each video chunk starts at an AVCC length prefix of its first sample.
    let first = sizes[0] as usize;
    for (n, off) in offsets(&buf, &t[0]).into_iter().enumerate() {
        let off = off as usize;
        let len = be32(&buf, off) as usize;
        assert!(len + 4 <= first, "chunk {n}");
        // The first NAL of a keyframe sample is the IDR (SPS and PPS are not
        // stored in the sample).
        assert_eq!(buf[off + 4] & 0x1F, 5, "chunk {n}");
        assert_eq!(len, 4, "chunk {n}");
    }
    // The track dimensions and codec entries are present.
    let stsd = stbl_box(&buf, &t[0], b"stsd").unwrap();
    assert_eq!(&buf[stsd.start + 12..stsd.start + 16], b"avc1");
    let stsd = stbl_box(&buf, &t[1], b"stsd").unwrap();
    assert_eq!(&buf[stsd.start + 12..stsd.start + 16], b"Opus");
}

#[test]
fn video_without_parameter_sets_in_first_keyframe_errors() {
    let mut w = writer();
    let err = w.video(&[0, 0, 0, 1, 0x65, 1, 2, 3], 0, true).unwrap_err();
    assert_eq!(err.kind(), io::ErrorKind::InvalidInput);
}

#[test]
fn faststart_keeps_mdat_and_offsets() {
    let mut w = writer();
    for i in 0..60u64 {
        w.video(&key_frame(i as u8), i * 3750, i % 12 == 0).unwrap();
        w.audio(&[i as u8; 30], 960).unwrap();
    }
    let src_buf = w.finish().unwrap().into_inner();
    let dir = tempfile::tempdir().unwrap();
    let (src, dst) = (dir.path().join("a.mp4"), dir.path().join("b.mp4"));
    std::fs::write(&src, &src_buf).unwrap();
    faststart(&src, &dst).unwrap();
    let out = std::fs::read(&dst).unwrap();
    let top: Vec<_> = walk(&out, 0..out.len()).into_iter().map(|b| b.0).collect();
    assert_eq!(top, vec![*b"ftyp", *b"moov", *b"mdat"]);
    let a = walk(&src_buf, 0..src_buf.len());
    let b = walk(&out, 0..out.len());
    let mdat_a = a.iter().find(|x| &x.0 == b"mdat").unwrap().1.clone();
    let mdat_b = b.iter().find(|x| &x.0 == b"mdat").unwrap().1.clone();
    assert_eq!(src_buf[mdat_a.clone()], out[mdat_b.clone()]);
    let shift = (mdat_b.start - mdat_a.start) as u64;
    for (ta, tb) in traks(&src_buf).iter().zip(traks(&out).iter()) {
        let (oa, ob) = (offsets(&src_buf, ta), offsets(&out, tb));
        assert_eq!(oa.len(), ob.len());
        for (x, y) in oa.iter().zip(&ob) {
            assert_eq!(*x + shift, *y);
            // Same bytes at the moved offset.
            assert_eq!(
                src_buf[*x as usize..*x as usize + 8],
                out[*y as usize..*y as usize + 8]
            );
        }
        assert_eq!(stsz(&src_buf, ta), stsz(&out, tb));
    }
    assert!(!dir.path().join(".b.mp4.tmp").exists());
}

#[test]
fn faststart_switches_to_co64_when_shifted_offsets_overflow() {
    let mut w = writer();
    w.pos = u64::from(u32::MAX) - 10; // stco just fits before the shift
    w.video(&key_frame(1), 0, true).unwrap();
    w.audio(&[1], 960).unwrap();
    // Offsets are huge but the real file is small: build the moov by hand
    // through shift_moov instead of touching disk.
    let buf = w.finish().unwrap().into_inner();
    let shifted = shift_moov(tail_moov(&buf), 1000).unwrap();
    let trak = traks(&shifted);
    assert!(stbl_box(&shifted, &trak[0], b"co64").is_some());
}

#[test]
fn bounded_memory_five_minutes_then_cap_errors() {
    let mut w = Mp4Writer::new(
        SinkSeek::default(),
        Some(VideoTrack {
            width: 320,
            height: 240,
        }),
        OpusTrack { pre_skip: 312 },
    )
    .unwrap();
    let caps = |w: &Mp4Writer<_>| {
        let v = w.video.as_ref().unwrap();
        [
            v.tables.sizes.capacity(),
            v.tables.stts.capacity(),
            v.tables.stsc.capacity(),
            v.tables.chunks.capacity(),
            v.tables.sync.capacity(),
            w.audio.tables.sizes.capacity(),
            w.audio.tables.stts.capacity(),
            w.audio.tables.stsc.capacity(),
            w.audio.tables.chunks.capacity(),
        ]
    };
    let before = caps(&w);
    let key = key_frame(1);
    let delta = delta_frame(2);
    // 5 minutes: per second, 24 video frames then 50 audio packets.
    for s in 0..300u64 {
        for f in 0..24u64 {
            let pts = (s * 24 + f) * 90_000 / 24;
            w.video(if f == 0 { &key } else { &delta }, pts, f == 0)
                .unwrap();
        }
        for _ in 0..50 {
            w.audio(&[5; 40], 960).unwrap();
        }
    }
    assert_eq!(caps(&w), before);
    // Past the hard cap a sample errors instead of growing.
    let mut n = w.audio.tables.samples();
    while n < MAX_AUDIO_SAMPLES {
        w.audio(&[5; 4], 960).unwrap();
        n += 1;
    }
    assert!(w.audio(&[5; 4], 960).is_err());
    assert_eq!(caps(&w), before);
    let mut pts = 300 * 90_000u64;
    let mut n = w.video.as_ref().unwrap().tables.samples();
    while n < MAX_VIDEO_SAMPLES {
        pts += 3750;
        w.video(&delta, pts, false).unwrap();
        n += 1;
    }
    assert!(w.video(&delta, pts + 3750, false).is_err());
    assert_eq!(caps(&w), before);
}
