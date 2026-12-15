//! Compact per-track sample tables and their `stbl` boxes. Every vector is
//! reserved once at its hard cap and never grows past it.

use std::io;

use super::boxes::{begin_full, end, u32be, u64be};

/// Sample table of one track.
pub(super) struct Tables {
    /// Sample sizes in bytes.
    pub sizes: Vec<u32>,
    /// Run-length `(count, delta)` decode durations.
    pub stts: Vec<(u32, u32)>,
    /// Run-length `(first_chunk, samples_per_chunk)`, 1-based chunks.
    pub stsc: Vec<(u32, u32)>,
    /// Absolute file offset of each chunk.
    pub chunks: Vec<u64>,
    /// 1-based sync sample indices (video only).
    pub sync: Vec<u32>,
    /// Sum of all durations pushed so far.
    pub duration: u64,
    cap: usize,
}

impl Tables {
    pub fn new(cap: usize, sync_cap: usize) -> Self {
        Self {
            sizes: Vec::with_capacity(cap),
            stts: Vec::with_capacity(cap),
            stsc: Vec::with_capacity(cap),
            chunks: Vec::with_capacity(cap),
            sync: Vec::with_capacity(sync_cap),
            duration: 0,
            cap,
        }
    }

    pub fn samples(&self) -> usize {
        self.sizes.len()
    }

    /// Records one sample; errors at the hard cap.
    pub fn push_sample(&mut self, size: u32, key: bool) -> io::Result<()> {
        if self.sizes.len() >= self.cap {
            return Err(io::Error::other("clip is longer than the sample table cap"));
        }
        if key {
            if self.sync.len() >= self.sync.capacity() {
                return Err(io::Error::other("too many sync samples"));
            }
            self.sync.push(self.sizes.len() as u32 + 1);
        }
        self.sizes.push(size);
        Ok(())
    }

    /// Adds one sample duration to the run-length `stts`.
    pub fn push_delta(&mut self, delta: u32) {
        self.duration += u64::from(delta);
        if let Some(last) = self.stts.last_mut()
            && last.1 == delta
        {
            last.0 += 1;
            return;
        }
        if self.stts.len() < self.cap {
            self.stts.push((1, delta));
        }
    }

    /// Records a finished chunk of `samples` samples starting at `offset`.
    pub fn push_chunk(&mut self, offset: u64, samples: u32) -> io::Result<()> {
        if self.chunks.len() >= self.cap {
            return Err(io::Error::other("too many chunks"));
        }
        self.chunks.push(offset);
        if self.stsc.last().map(|r| r.1) != Some(samples) {
            self.stsc.push((self.chunks.len() as u32, samples));
        }
        Ok(())
    }

    /// The `stbl` box around `stsd`.
    pub fn stbl(&self, stsd: &[u8], video: bool) -> Vec<u8> {
        let mut out = Vec::new();
        let at = super::boxes::begin(&mut out, b"stbl");
        out.extend_from_slice(stsd);

        let b = begin_full(&mut out, b"stts", 0, 0);
        u32be(&mut out, self.stts.len() as u32);
        for &(count, delta) in &self.stts {
            u32be(&mut out, count);
            u32be(&mut out, delta);
        }
        end(&mut out, b);

        let b = begin_full(&mut out, b"stsc", 0, 0);
        u32be(&mut out, self.stsc.len() as u32);
        for &(first, per) in &self.stsc {
            u32be(&mut out, first);
            u32be(&mut out, per);
            u32be(&mut out, 1);
        }
        end(&mut out, b);

        let b = begin_full(&mut out, b"stsz", 0, 0);
        u32be(&mut out, 0);
        u32be(&mut out, self.sizes.len() as u32);
        for &s in &self.sizes {
            u32be(&mut out, s);
        }
        end(&mut out, b);

        write_chunk_offsets(&mut out, &self.chunks);

        if video {
            let b = begin_full(&mut out, b"stss", 0, 0);
            u32be(&mut out, self.sync.len() as u32);
            for &i in &self.sync {
                u32be(&mut out, i);
            }
            end(&mut out, b);
        }
        end(&mut out, at);
        out
    }
}

/// `stco`, or `co64` when any offset does not fit 32 bits.
pub(super) fn write_chunk_offsets(out: &mut Vec<u8>, offsets: &[u64]) {
    let wide = offsets.iter().any(|&o| o > u64::from(u32::MAX));
    let b = begin_full(out, if wide { b"co64" } else { b"stco" }, 0, 0);
    u32be(out, offsets.len() as u32);
    for &o in offsets {
        if wide {
            u64be(out, o);
        } else {
            u32be(out, o as u32);
        }
    }
    end(out, b);
}
