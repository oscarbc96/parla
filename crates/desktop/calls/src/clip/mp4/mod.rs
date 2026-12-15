//! A pure MP4 muxer: H.264 (Annex B in, AVCC out) and Opus (mono, 48 kHz)
//! into a progressive file, written over any `Write + Seek`. No platform
//! code; the file layout is `ftyp`, `mdat` (64-bit size, patched at
//! [`Mp4Writer::finish`]), `moov`. [`faststart`] moves `moov` to the front.
//!
//! Memory is bounded: samples go straight to the writer through a 64 KiB
//! buffer, and only compact tables are kept (run-length `stts` and `stsc`,
//! `u32` sizes, sync indices, chunk offsets), reserved once for the longest
//! clip. A sample past the hard cap is an error, never a reallocation.

mod boxes;
mod tables;
#[cfg(test)]
mod tests;

use std::fs::File;
use std::io::{self, BufReader, BufWriter, Read, Seek, SeekFrom, Write};
use std::path::Path;

use boxes::{begin, end};
use tables::Tables;

use crate::video::h264;

/// Video timescale (the pts unit of [`Mp4Writer::video`]).
pub const VIDEO_TIMESCALE: u32 = 90_000;
/// Audio timescale (samples at 48 kHz).
pub const AUDIO_TIMESCALE: u32 = 48_000;

/// A chunk is cut after this much media: 500 ms.
const CHUNK_VIDEO_TICKS: u64 = VIDEO_TIMESCALE as u64 / 2;
const CHUNK_AUDIO_SAMPLES: u64 = AUDIO_TIMESCALE as u64 / 2;

/// Hard caps: the longest clip (`MAX_CLIP_MS`, five minutes) at 60 fps
/// video and 20 ms Opus packets, plus headroom.
pub const MAX_VIDEO_SAMPLES: usize = 20_000;
/// See [`MAX_VIDEO_SAMPLES`].
pub const MAX_AUDIO_SAMPLES: usize = 16_000;
const MAX_SYNC_SAMPLES: usize = 4_096;

const WRITE_BUFFER: usize = 64 * 1024;

/// The video track.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct VideoTrack {
    /// Frame width in pixels.
    pub width: u16,
    /// Frame height in pixels.
    pub height: u16,
}

/// The Opus audio track: mono, 48 kHz.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct OpusTrack {
    /// Samples the decoder drops at the start (the encoder lookahead).
    pub pre_skip: u16,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Video,
    Audio,
}

/// The chunk being filled.
struct Chunk {
    kind: Kind,
    offset: u64,
    samples: u32,
    /// Video: pts of the first sample. Audio: unused.
    first_pts: u64,
    /// Audio: samples so far.
    audio_samples: u64,
}

struct VideoState {
    track: VideoTrack,
    tables: Tables,
    sps_pps: Option<(Vec<u8>, Vec<u8>)>,
    first_pts: u64,
    last_pts: u64,
    last_delta: u32,
}

struct AudioState {
    track: OpusTrack,
    tables: Tables,
    total_samples: u64,
}

/// MP4 muxer over `W`.
pub struct Mp4Writer<W: Write + Seek> {
    out: BufWriter<W>,
    /// Bytes written so far (the file offset of the next byte).
    pos: u64,
    mdat_start: u64,
    video: Option<VideoState>,
    audio: AudioState,
    chunk: Option<Chunk>,
}

fn invalid(msg: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, msg.to_string())
}

impl<W: Write + Seek> Mp4Writer<W> {
    /// Starts a file at the current position of `out` (which must be 0).
    pub fn new(out: W, video: Option<VideoTrack>, audio: OpusTrack) -> io::Result<Self> {
        let mut out = BufWriter::with_capacity(WRITE_BUFFER, out);
        let ftyp = boxes::ftyp();
        out.write_all(&ftyp)?;
        let mdat_start = ftyp.len() as u64;
        out.write_all(&boxes::mdat_header(0))?;
        Ok(Self {
            out,
            pos: mdat_start + 16,
            mdat_start,
            video: video.map(|track| VideoState {
                track,
                tables: Tables::new(MAX_VIDEO_SAMPLES, MAX_SYNC_SAMPLES),
                sps_pps: None,
                first_pts: 0,
                last_pts: 0,
                last_delta: 0,
            }),
            audio: AudioState {
                track: audio,
                tables: Tables::new(MAX_AUDIO_SAMPLES, 0),
                total_samples: 0,
            },
            chunk: None,
        })
    }

    /// Adds one H.264 access unit in Annex B at `pts_90k`. The first
    /// keyframe supplies the SPS and PPS; a sample before the first keyframe
    /// is dropped (`Ok`, nothing written). Presentation times must increase.
    /// Errors without a video track, on a keyframe lacking parameter sets
    /// (before any were seen), a pts that does not increase, or at the cap.
    pub fn video(&mut self, annexb: &[u8], pts_90k: u64, key: bool) -> io::Result<()> {
        let Some(v) = self.video.as_mut() else {
            return Err(invalid("no video track"));
        };
        if v.tables.samples() == 0 && !key {
            return Ok(());
        }
        if v.tables.samples() >= MAX_VIDEO_SAMPLES {
            return Err(io::Error::other("clip is longer than the sample table cap"));
        }
        if v.tables.samples() > 0 && pts_90k <= v.last_pts {
            return Err(invalid("video pts must increase"));
        }
        if key && v.sps_pps.is_none() {
            v.sps_pps = Some(
                h264::parameter_sets(annexb)
                    .filter(|(sps, _)| sps.len() >= 4)
                    .ok_or_else(|| invalid("first keyframe has no SPS and PPS"))?,
            );
        }
        let data = h264::to_avcc(annexb, true);
        let size = u32::try_from(data.len()).map_err(|_| invalid("sample too large"))?;
        // Check the cap before any state changes.
        if v.tables.samples() > 0 {
            let delta = u32::try_from(pts_90k - v.last_pts)
                .map_err(|_| invalid("video pts gap too large"))?;
            v.tables.push_delta(delta);
            v.last_delta = delta;
        } else {
            v.first_pts = pts_90k;
        }
        v.tables.push_sample(size, key)?;
        v.last_pts = pts_90k;
        let cut = match &self.chunk {
            Some(c) => c.kind != Kind::Video || pts_90k - c.first_pts >= CHUNK_VIDEO_TICKS,
            None => false,
        };
        self.place(Kind::Video, pts_90k, 0, cut, &data)
    }

    /// Adds one Opus packet of `samples` samples (48 kHz).
    pub fn audio(&mut self, packet: &[u8], samples: u32) -> io::Result<()> {
        let size = u32::try_from(packet.len()).map_err(|_| invalid("packet too large"))?;
        self.audio.tables.push_sample(size, false)?;
        self.audio.tables.push_delta(samples);
        self.audio.total_samples += u64::from(samples);
        let cut = match &self.chunk {
            Some(c) => c.kind != Kind::Audio || c.audio_samples >= CHUNK_AUDIO_SAMPLES,
            None => false,
        };
        self.place(Kind::Audio, 0, u64::from(samples), cut, packet)
    }

    /// Writes `data` into the current chunk, first closing it when `cut`.
    fn place(
        &mut self,
        kind: Kind,
        pts: u64,
        audio_samples: u64,
        cut: bool,
        data: &[u8],
    ) -> io::Result<()> {
        if cut {
            self.close_chunk()?;
        }
        let chunk = self.chunk.get_or_insert(Chunk {
            kind,
            offset: self.pos,
            samples: 0,
            first_pts: pts,
            audio_samples: 0,
        });
        chunk.samples += 1;
        chunk.audio_samples += audio_samples;
        self.out.write_all(data)?;
        self.pos += data.len() as u64;
        Ok(())
    }

    fn close_chunk(&mut self) -> io::Result<()> {
        let Some(c) = self.chunk.take() else {
            return Ok(());
        };
        match c.kind {
            Kind::Video => {
                let v = self
                    .video
                    .as_mut()
                    .ok_or_else(|| invalid("no video track"))?;
                v.tables.push_chunk(c.offset, c.samples)
            }
            Kind::Audio => self.audio.tables.push_chunk(c.offset, c.samples),
        }
    }

    /// Writes `moov`, patches the `mdat` size and returns the writer.
    /// Errors when a video track has no keyframe.
    pub fn finish(mut self) -> io::Result<W> {
        self.close_chunk()?;
        let moov = self.build_moov()?;
        self.out.flush()?;
        let mdat_size = self.pos - self.mdat_start;
        let mut w = self.out.into_inner().map_err(|e| e.into_error())?;
        w.seek(SeekFrom::Start(self.mdat_start + 8))?;
        w.write_all(&mdat_size.to_be_bytes())?;
        w.seek(SeekFrom::End(0))?;
        w.write_all(&moov)?;
        w.flush()?;
        Ok(w)
    }

    fn build_moov(&mut self) -> io::Result<Vec<u8>> {
        let mut traks = Vec::new();
        let mut movie_ms: u64 = 0;
        let mut next_id = 1u32;
        if let Some(v) = self.video.as_mut() {
            let (sps, pps) = v
                .sps_pps
                .clone()
                .ok_or_else(|| invalid("video track has no keyframe"))?;
            // The last sample reuses the previous duration.
            let last = if v.last_delta == 0 {
                3000
            } else {
                v.last_delta
            };
            v.tables.push_delta(last);
            let offset_ms = v.first_pts * 1000 / u64::from(VIDEO_TIMESCALE);
            let dur_ms = v.tables.duration * 1000 / u64::from(VIDEO_TIMESCALE);
            let mut edits = Vec::new();
            if offset_ms > 0 {
                edits.push((offset_ms as u32, -1));
            }
            edits.push((dur_ms as u32, 0));
            movie_ms = movie_ms.max(offset_ms + dur_ms);
            let avcc = boxes::avcc(&sps, &pps);
            let stsd = boxes::stsd_video(v.track.width, v.track.height, &avcc);
            traks.push(track(
                next_id,
                Some((v.track.width, v.track.height)),
                (offset_ms + dur_ms) as u32,
                &edits,
                VIDEO_TIMESCALE,
                v.tables.duration as u32,
                &v.tables.stbl(&stsd, true),
            ));
            next_id += 1;
        }
        let a = &self.audio;
        let pre = u64::from(a.track.pre_skip);
        let dur_ms = a.total_samples.saturating_sub(pre) * 1000 / u64::from(AUDIO_TIMESCALE);
        movie_ms = movie_ms.max(dur_ms);
        let stsd = boxes::stsd_opus(a.track.pre_skip);
        traks.push(track(
            next_id,
            None,
            dur_ms as u32,
            &[(dur_ms as u32, i32::from(a.track.pre_skip))],
            AUDIO_TIMESCALE,
            a.tables.duration as u32,
            &a.tables.stbl(&stsd, false),
        ));
        next_id += 1;

        let mut out = Vec::new();
        let m = begin(&mut out, b"moov");
        out.extend_from_slice(&boxes::mvhd(movie_ms as u32, next_id));
        for t in traks {
            out.extend_from_slice(&t);
        }
        end(&mut out, m);
        Ok(out)
    }
}

/// One `trak`. `size` marks a video track.
fn track(
    id: u32,
    size: Option<(u16, u16)>,
    movie_duration: u32,
    edits: &[(u32, i32)],
    timescale: u32,
    media_duration: u32,
    stbl: &[u8],
) -> Vec<u8> {
    let mut out = Vec::new();
    let trak = begin(&mut out, b"trak");
    out.extend_from_slice(&boxes::tkhd(id, movie_duration, size));
    out.extend_from_slice(&boxes::edts(edits));
    let mdia = begin(&mut out, b"mdia");
    out.extend_from_slice(&boxes::mdhd(timescale, media_duration));
    let video = size.is_some();
    out.extend_from_slice(&boxes::hdlr(
        if video { b"vide" } else { b"soun" },
        if video {
            "VideoHandler"
        } else {
            "SoundHandler"
        },
    ));
    let minf = begin(&mut out, b"minf");
    out.extend_from_slice(&boxes::media_header(video));
    out.extend_from_slice(&boxes::dinf());
    out.extend_from_slice(stbl);
    end(&mut out, minf);
    end(&mut out, mdia);
    end(&mut out, trak);
    out
}

// ---------------------------------------------------------------- faststart

fn bad(msg: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, msg.to_string())
}

/// Rewrites `moov` with every chunk offset shifted by `shift`, switching
/// `stco` to `co64` where an offset no longer fits 32 bits.
fn shift_moov(moov: &[u8], shift: u64) -> io::Result<Vec<u8>> {
    shift_boxes(moov, shift)
}

fn shift_boxes(buf: &[u8], shift: u64) -> io::Result<Vec<u8>> {
    let mut out = Vec::with_capacity(buf.len() + 64);
    let mut pos = 0usize;
    while pos < buf.len() {
        let head = buf.get(pos..pos + 8).ok_or_else(|| bad("truncated box"))?;
        let size = u32::from_be_bytes([head[0], head[1], head[2], head[3]]) as usize;
        let kind: [u8; 4] = [head[4], head[5], head[6], head[7]];
        if size < 8 || pos + size > buf.len() {
            return Err(bad("box size out of range"));
        }
        let payload = &buf[pos + 8..pos + size];
        match &kind {
            b"moov" | b"trak" | b"mdia" | b"minf" | b"stbl" => {
                let at = begin(&mut out, &kind);
                out.extend_from_slice(&shift_boxes(payload, shift)?);
                end(&mut out, at);
            }
            b"stco" | b"co64" => {
                let wide = &kind == b"co64";
                let width = if wide { 8 } else { 4 };
                if payload.len() < 8 {
                    return Err(bad("short chunk offset box"));
                }
                let n =
                    u32::from_be_bytes([payload[4], payload[5], payload[6], payload[7]]) as usize;
                let body = &payload[8..];
                if body.len() < n * width {
                    return Err(bad("chunk offset box shorter than its count"));
                }
                let offsets: Vec<u64> = (0..n)
                    .map(|i| {
                        let b = &body[i * width..(i + 1) * width];
                        let v = if wide {
                            u64::from_be_bytes(b.try_into().unwrap_or([0; 8]))
                        } else {
                            u64::from(u32::from_be_bytes(b.try_into().unwrap_or([0; 4])))
                        };
                        v + shift
                    })
                    .collect();
                tables::write_chunk_offsets(&mut out, &offsets);
            }
            _ => out.extend_from_slice(&buf[pos..pos + size]),
        }
        pos += size;
    }
    Ok(out)
}

/// Rewrites a file made by [`Mp4Writer`] (`ftyp`, `mdat`, `moov`) as `ftyp`,
/// `moov`, `mdat` so playback can start before the download ends. Writes a
/// temporary sibling of `dst` through a 64 KiB buffer, then renames it over
/// `dst`. The `mdat` bytes are copied unchanged; every chunk offset moves by
/// the size of `moov`.
pub fn faststart(src: &Path, dst: &Path) -> io::Result<()> {
    let name = dst
        .file_name()
        .ok_or_else(|| invalid("destination has no file name"))?
        .to_string_lossy()
        .into_owned();
    let tmp = dst.with_file_name(format!(".{name}.tmp"));
    let result = faststart_to(src, &tmp).and_then(|()| std::fs::rename(&tmp, dst));
    if result.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    result
}

fn faststart_to(src: &Path, tmp: &Path) -> io::Result<()> {
    let mut input = BufReader::with_capacity(WRITE_BUFFER, File::open(src)?);
    let len = input.get_ref().metadata()?.len();
    let mut ftyp = None;
    let mut moov = None;
    let mut mdat = None; // (offset, size)
    let mut pos = 0u64;
    while pos < len {
        input.seek(SeekFrom::Start(pos))?;
        let mut head = [0u8; 8];
        input.read_exact(&mut head)?;
        let mut size = u64::from(u32::from_be_bytes([head[0], head[1], head[2], head[3]]));
        if size == 1 {
            let mut big = [0u8; 8];
            input.read_exact(&mut big)?;
            size = u64::from_be_bytes(big);
        } else if size == 0 {
            size = len - pos;
        }
        if size < 8 || pos + size > len {
            return Err(bad("top-level box size out of range"));
        }
        match &head[4..8] {
            b"ftyp" | b"moov" => {
                input.seek(SeekFrom::Start(pos))?;
                let mut data = vec![0u8; size as usize];
                input.read_exact(&mut data)?;
                if &head[4..8] == b"ftyp" {
                    ftyp = Some(data);
                } else {
                    moov = Some(data);
                }
            }
            b"mdat" => mdat = Some((pos, size)),
            _ => {}
        }
        pos += size;
    }
    let (Some(ftyp), Some(moov), Some((mdat_at, mdat_size))) = (ftyp, moov, mdat) else {
        return Err(bad("file lacks ftyp, moov or mdat"));
    };
    // Moving moov in front of mdat shifts every offset by the new moov size,
    // which can itself grow when stco becomes co64: iterate to a fixpoint.
    let mut guess = moov.len() as u64;
    let new_moov = loop {
        let candidate = shift_moov(&moov, guess)?;
        if candidate.len() as u64 == guess {
            break candidate;
        }
        guess = candidate.len() as u64;
    };
    // The old offsets already include ftyp; the layout keeps ftyp first.
    // mdat moved from after ftyp to after ftyp + moov: shift = moov size.
    let mut out = BufWriter::with_capacity(WRITE_BUFFER, File::create(tmp)?);
    out.write_all(&ftyp)?;
    out.write_all(&new_moov)?;
    input.seek(SeekFrom::Start(mdat_at))?;
    let mut limited = (&mut input).take(mdat_size);
    io::copy(&mut limited, &mut out)?;
    out.flush()?;
    let file = out.into_inner().map_err(|e| e.into_error())?;
    file.sync_all()?;
    Ok(())
}
